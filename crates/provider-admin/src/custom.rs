//! The custom providers (OpenAI-compatible endpoints): the contract checks of `ipc-custom-providers.ts`, the input
//! parsers of `custom-provider-inputs.ts` and `CustomProviderStore` (src/main/custom-provider-store.ts), saved in
//! `<userData>/codebot-custom-providers-v1.json` with the key and headers sealed by the app's secret cipher.
use crate::failure::{Failure, Result};
use crate::versions::js_trim;
use codebot_services::Cipher;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// `CUSTOM_PROVIDERS_FILE`.
pub const CUSTOM_PROVIDERS_FILE: &str = "codebot-custom-providers-v1.json";
pub const DEFAULT_HARNESS: &str = "opencode";
pub const HARNESSES: [&str; 2] = ["opencode", "pi"];
const API_KEY_LIMIT: usize = 4_096;
const BASE_URL_LIMIT: usize = 2_048;
const MODELS_LIMIT: usize = 64;
const HEADERS_LIMIT: usize = 32;
const CONTEXT_WINDOW: (f64, f64) = (1_024.0, 100_000_000.0);
const MAX_OUTPUT: (f64, f64) = (256.0, 1_000_000.0);
const IDENTIFIER_LIMIT: usize = 128;
const AGENT_NAME_LIMIT: usize = 80;
const MODEL_NAME_LIMIT: usize = 160;
const INPUT_KINDS: [&str; 2] = ["image", "pdf"];
const REASONING_EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const RESERVED_AT_RELEASE: [&str; 4] = ["codex", "claude", "grok", "opencode"];

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `parseHttpUrl(value)`: an `http:` or `https:` address (`new URL(value.trim())`).
pub fn parse_http_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(js_trim(value)).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// `sameCustomProviderOrigin(a, b)`.
pub fn same_origin(a: &str, b: &str) -> bool {
    match (parse_http_url(a), parse_http_url(b)) {
        (Some(first), Some(second)) => first.origin() == second.origin(),
        _ => false,
    }
}

fn is_ordered_subset(known: &[&str], value: &Value) -> bool {
    let Some(items) = value.as_array().filter(|items| !items.is_empty()) else { return false };
    let mut previous: isize = -1;
    for item in items {
        let index = item.as_str().and_then(|item| known.iter().position(|known| *known == item)).map_or(-1, |i| i as isize);
        if index <= previous {
            return false;
        }
        previous = index;
    }
    true
}

fn is_empty_list(value: &Value) -> bool {
    value.as_array().is_some_and(Vec::is_empty)
}

/// `isCustomProviderInputs(value)`.
pub fn is_inputs(value: &Value) -> bool {
    is_empty_list(value) || is_ordered_subset(&INPUT_KINDS, value)
}

/// `isCustomProviderModelEfforts(value)`.
pub fn is_model_efforts(value: &Value) -> bool {
    is_empty_list(value) || is_ordered_subset(&REASONING_EFFORTS, value)
}

fn is_safe_integer_between(value: &Value, (min, max): (f64, f64)) -> bool {
    value.as_f64().is_some_and(|number| number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0 && number >= min && number <= max)
}

/// `isCustomProviderContextWindow(value)`.
pub fn is_context_window(value: &Value) -> bool {
    is_safe_integer_between(value, CONTEXT_WINDOW)
}

/// `isCustomProviderMaxOutput(value)`.
pub fn is_max_output(value: &Value) -> bool {
    is_safe_integer_between(value, MAX_OUTPUT)
}

/// `isGpuStatusUrl(value)`.
fn is_gpu_status_url(value: &Value) -> bool {
    value
        .as_str()
        .filter(|text| js_len(text) <= BASE_URL_LIMIT)
        .and_then(parse_http_url)
        .is_some_and(|url| url.username().is_empty() && url.password().is_none())
}

/// `isLocalModelServerSettings(value)`.
pub fn is_local_server_settings(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.get("monitored").is_none_or(Value::is_boolean)
            && object.get("gpuStatusUrl").is_none_or(is_gpu_status_url)
            && object.get("gpuStatusUsesKey").is_none_or(Value::is_boolean)
    })
}

/// `isAgentModel(value)`.
pub fn is_agent_model(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else { return false };
    js_len(value) <= 160 && first.is_ascii_alphanumeric() && chars.all(|c| c.is_ascii_alphanumeric() || "._:/[],=-".contains(c))
}

/// `composedCustomModelId(providerId, modelId)`.
pub fn composed_model_id(provider_id: &str, model_id: &str) -> String {
    let plain = format!("{provider_id}/{model_id}");
    let escapable = model_id.chars().all(|c| c.is_ascii_alphanumeric() || "._:/[],!#$%&()*+;<>?@^{|}~=-".contains(c));
    if is_agent_model(&plain) || !escapable {
        return plain;
    }
    let escaped: String = model_id
        .chars()
        .map(|c| if "!#$%&()*+;<>?@^{|}~=".contains(c) { format!("={:X}", c as u32) } else { c.to_string() })
        .collect();
    format!("{provider_id}/{escaped}")
}

/// `isCustomProviderId(value)`.
pub fn is_provider_id(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        js_len(id) <= IDENTIFIER_LIMIT
            && id.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
            && !RESERVED_AT_RELEASE.contains(&id)
    })
}

/// `isNewCustomProviderId(value)`.
pub fn is_new_provider_id(value: &Value) -> bool {
    is_provider_id(value) && !value.as_str().is_some_and(crate::providers::is_agent_provider)
}

/// `isCustomProviderHeaderName(value)`.
pub(crate) fn is_header_name(value: &Value) -> bool {
    value.as_str().is_some_and(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(c)))
}

/// `requireString(value, field, maxLength)` of validation.ts.
pub fn require_string(value: Option<&Value>, field: &str, max_length: usize) -> Result<String> {
    let Some(text) = value.and_then(Value::as_str).filter(|text| !js_trim(text).is_empty()) else {
        return Err(Failure::message(format!("{field} is required.")));
    };
    if js_len(text) > max_length {
        return Err(Failure::message(format!("{field} is too long.")));
    }
    Ok(text.to_owned())
}

/// `CustomProviderModel`, in the key order of `copyModel`.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub context_window: Option<Value>,
    pub max_output: Option<Value>,
    pub reasoning_efforts: Option<Value>,
    pub inputs: Option<Value>,
}

impl Model {
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), Value::from(self.id.clone()));
        out.insert("name".into(), Value::from(self.name.clone()));
        for (key, value) in [
            ("contextWindow", &self.context_window),
            ("maxOutput", &self.max_output),
            ("reasoningEfforts", &self.reasoning_efforts),
            ("inputs", &self.inputs),
        ] {
            if let Some(value) = value {
                out.insert(key.into(), value.clone());
            }
        }
        Value::Object(out)
    }

    /// `modelSchema.parse(value)`: the optional fields that fail their check are left out.
    fn stored(value: &Value) -> Option<Model> {
        let object = value.as_object()?;
        let field = |key: &str, check: fn(&Value) -> bool| object.get(key).filter(|value| check(value)).cloned();
        Some(Model {
            id: object.get("id")?.as_str()?.to_owned(),
            name: object.get("name")?.as_str()?.to_owned(),
            context_window: field("contextWindow", is_context_window),
            max_output: field("maxOutput", is_max_output),
            reasoning_efforts: field("reasoningEfforts", is_model_efforts),
            inputs: field("inputs", is_inputs),
        })
    }
}

/// `CustomProviderHeader` (`value: None` in an update input: keep the saved value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header<V = String> {
    pub name: String,
    pub value: V,
}

/// `SaveCustomProviderInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveInput {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub models: Vec<Model>,
    pub headers: Vec<Header>,
    pub harness: Option<String>,
}

impl SaveInput {
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), Value::from(self.id.clone()));
        out.insert("name".into(), Value::from(self.name.clone()));
        out.insert("baseUrl".into(), Value::from(self.base_url.clone()));
        out.insert("apiKey".into(), self.api_key.clone().map_or(Value::Null, Value::from));
        out.insert("models".into(), Value::Array(self.models.iter().map(Model::to_json).collect()));
        out.insert("headers".into(), headers_json(&self.headers));
        if let Some(harness) = &self.harness {
            out.insert("harness".into(), Value::from(harness.clone()));
        }
        Value::Object(out)
    }
}

/// `UpdateCustomProviderInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInput {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub models: Vec<Model>,
    pub api_key: Option<String>,
    pub headers: Option<Vec<Header<Option<String>>>>,
    pub harness: Option<String>,
}

impl UpdateInput {
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), Value::from(self.id.clone()));
        out.insert("name".into(), Value::from(self.name.clone()));
        out.insert("baseUrl".into(), Value::from(self.base_url.clone()));
        out.insert("models".into(), Value::Array(self.models.iter().map(Model::to_json).collect()));
        if let Some(key) = &self.api_key {
            out.insert("apiKey".into(), Value::from(key.clone()));
        }
        if let Some(headers) = &self.headers {
            let list = headers.iter().map(|header| json!({ "name": header.name, "value": header.value })).collect();
            out.insert("headers".into(), Value::Array(list));
        }
        if let Some(harness) = &self.harness {
            out.insert("harness".into(), Value::from(harness.clone()));
        }
        Value::Object(out)
    }
}

fn headers_json(headers: &[Header]) -> Value {
    Value::Array(headers.iter().map(|header| json!({ "name": header.name, "value": header.value })).collect())
}

/// `parseBaseUrl(value)`.
pub fn parse_base_url(value: Option<&Value>) -> Result<String> {
    let text = require_string(value, "Base URL", BASE_URL_LIMIT)?;
    let url = url::Url::parse(&text).map_err(|_| Failure::text("error.provider.baseUrlInvalid"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::text("error.provider.baseUrlProtocol"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Failure::text("error.provider.baseUrlCredentials"));
    }
    Ok(text)
}

fn parse_models(provider_id: &str, value: Option<&Value>) -> Result<Vec<Model>> {
    let Some(entries) = value.and_then(Value::as_array).filter(|entries| !entries.is_empty()) else {
        return Err(Failure::text("error.provider.modelsRequired"));
    };
    if entries.len() > MODELS_LIMIT {
        return Err(Failure::text("error.provider.modelsTooMany"));
    }
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let Some(entry) = entry.as_object() else { return Err(Failure::message("Every model needs an ID and a name.")) };
        let id = require_string(entry.get("id"), "Model ID", IDENTIFIER_LIMIT)?;
        let listed = composed_model_id(provider_id, &id);
        if !is_agent_model(&listed) {
            return Err(Failure::text("error.provider.modelIdCharacter"));
        }
        if !seen.insert(listed) {
            return Err(Failure::text("error.provider.modelIdDuplicate"));
        }
        let name = require_string(entry.get("name"), "Model name", MODEL_NAME_LIMIT)?;
        let mut model = Model { id, name, context_window: None, max_output: None, reasoning_efforts: None, inputs: None };
        if let Some(value) = entry.get("contextWindow") {
            if !is_context_window(value) {
                return Err(Failure::text_with(
                    "error.provider.contextWindowInvalid",
                    &[("min", "1024".into()), ("max", "100000000".into())],
                ));
            }
            model.context_window = Some(value.clone());
        }
        if let Some(value) = entry.get("maxOutput") {
            if !is_max_output(value) {
                return Err(Failure::text_with("error.provider.maxOutputInvalid", &[("min", "256".into()), ("max", "1000000".into())]));
            }
            model.max_output = Some(value.clone());
        }
        if let Some(value) = entry.get("reasoningEfforts") {
            if !is_model_efforts(value) {
                return Err(Failure::text("error.provider.reasoningEffortsInvalid"));
            }
            model.reasoning_efforts = Some(value.clone());
        }
        if let Some(value) = entry.get("inputs") {
            if !is_inputs(value) {
                return Err(Failure::text("error.provider.inputsInvalid"));
            }
            model.inputs = Some(value.clone());
        }
        models.push(model);
    }
    Ok(models)
}

fn parse_header_value(value: Option<&Value>) -> Result<String> {
    match value.and_then(Value::as_str) {
        Some(text) if js_len(text) <= API_KEY_LIMIT => Ok(text.to_owned()),
        _ => Err(Failure::text("error.provider.headerValueInvalid")),
    }
}

fn parse_header_list<T>(value: Option<&Value>, parse_value: impl Fn(Option<&Value>) -> Result<T>) -> Result<Vec<Header<T>>> {
    let Some(value) = value else { return Ok(Vec::new()) };
    let Some(entries) = value.as_array() else { return Err(Failure::message("The headers are not a list.")) };
    if entries.len() > HEADERS_LIMIT {
        return Err(Failure::text("error.provider.headersTooMany"));
    }
    let mut headers = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let Some(entry) = entry.as_object() else { return Err(Failure::message("Every header needs a name and a value.")) };
        let name = entry.get("name").filter(|name| is_header_name(name)).and_then(Value::as_str);
        let Some(name) = name else { return Err(Failure::text("error.provider.headerNameCharacter")) };
        if js_len(name) > IDENTIFIER_LIMIT {
            return Err(Failure::text("error.provider.headerNameTooLong"));
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(Failure::text("error.provider.headerNameDuplicate"));
        }
        headers.push(Header { name: name.to_owned(), value: parse_value(entry.get("value"))? });
    }
    Ok(headers)
}

/// `parseApiKey(value)`.
pub fn parse_api_key(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = js_trim(text);
            if trimmed.is_empty() {
                return Ok(None);
            }
            if js_len(trimmed) > API_KEY_LIMIT {
                return Err(Failure::text("error.provider.apiKeyTooLong"));
            }
            Ok(Some(trimmed.to_owned()))
        }
        Some(_) => Err(Failure::message("The API key is not text.")),
    }
}

fn parse_harness(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(value) => match value.as_str().filter(|harness| HARNESSES.contains(harness)) {
            Some(harness) => Ok(Some(harness.to_owned())),
            None => Err(Failure::message("Invalid harness.")),
        },
    }
}

fn endpoint(input: &Value) -> Result<&Map<String, Value>> {
    input.as_object().ok_or_else(|| Failure::message("Invalid endpoint."))
}

/// `parseSaveCustomProvider(input)`.
pub fn parse_save(input: &Value) -> Result<SaveInput> {
    let input = endpoint(input)?;
    let id = input.get("id").filter(|id| is_new_provider_id(id)).and_then(Value::as_str);
    let Some(id) = id.map(str::to_owned) else { return Err(Failure::text("error.provider.idInvalid")) };
    let harness = parse_harness(input.get("harness"))?;
    Ok(SaveInput {
        name: require_string(input.get("name"), "Display name", AGENT_NAME_LIMIT)?,
        base_url: parse_base_url(input.get("baseUrl"))?,
        api_key: parse_api_key(input.get("apiKey"))?,
        models: parse_models(&id, input.get("models"))?,
        headers: parse_header_list(input.get("headers"), parse_header_value)?,
        harness,
        id,
    })
}

/// `parseUpdateCustomProvider(input)`.
pub fn parse_update(input: &Value) -> Result<UpdateInput> {
    let input = endpoint(input)?;
    let id = input.get("id").filter(|id| is_provider_id(id)).and_then(Value::as_str);
    let Some(id) = id.map(str::to_owned) else { return Err(Failure::text("error.provider.idInvalid")) };
    if input.get("apiKey") == Some(&Value::Null) {
        return Err(Failure::message("The API key is not text."));
    }
    let api_key = parse_api_key(input.get("apiKey"))?;
    let harness = parse_harness(input.get("harness"))?;
    Ok(UpdateInput {
        name: require_string(input.get("name"), "Display name", AGENT_NAME_LIMIT)?,
        base_url: parse_base_url(input.get("baseUrl"))?,
        models: parse_models(&id, input.get("models"))?,
        api_key,
        headers: match input.get("headers") {
            None => None,
            Some(headers) => Some(parse_header_list(Some(headers), |value| match value {
                Some(Value::Null) => Ok(None),
                other => parse_header_value(other).map(Some),
            })?),
        },
        harness,
        id,
    })
}

/// `parseDeleteCustomProvider(input)`: the id.
pub fn parse_delete(input: &Value) -> Result<String> {
    let input = endpoint(input)?;
    input
        .get("id")
        .filter(|id| is_provider_id(id))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Failure::text("error.provider.idInvalid"))
}

/// The opened secret of an endpoint (`ProviderSecret`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Secret {
    api_key: Option<String>,
    headers: Vec<Header>,
}

impl Secret {
    fn to_json(&self) -> Value {
        json!({ "apiKey": self.api_key, "headers": headers_json(&self.headers) })
    }
}

/// A saved endpoint (`StoredEntry`), in the key order of the file.
#[derive(Debug, Clone, PartialEq)]
struct Stored {
    id: String,
    name: String,
    base_url: String,
    models: Vec<Model>,
    /// `None`: no `secret` key; `Some(None)`: `null`.
    secret: Option<Option<String>>,
    harness: Option<String>,
    machine: Option<Value>,
}

impl Stored {
    fn parse(value: &Value) -> Option<Stored> {
        let object = value.as_object()?;
        let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_owned);
        let models = object.get("models")?.as_array()?.iter().map(Model::stored).collect::<Option<Vec<_>>>()?;
        let secret = match object.get("secret") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::String(sealed)) => Some(Some(sealed.clone())),
            Some(_) => return None,
        };
        Some(Stored {
            id: text("id")?,
            name: text("name")?,
            base_url: text("baseUrl")?,
            models,
            secret,
            harness: object.get("harness").and_then(Value::as_str).filter(|harness| HARNESSES.contains(harness)).map(str::to_owned),
            machine: object.get("machine").filter(|machine| is_local_server_settings(machine)).cloned(),
        })
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), Value::from(self.id.clone()));
        out.insert("name".into(), Value::from(self.name.clone()));
        out.insert("baseUrl".into(), Value::from(self.base_url.clone()));
        out.insert("models".into(), Value::Array(self.models.iter().map(Model::to_json).collect()));
        if let Some(secret) = &self.secret {
            out.insert("secret".into(), secret.clone().map_or(Value::Null, Value::from));
        }
        if let Some(harness) = &self.harness {
            out.insert("harness".into(), Value::from(harness.clone()));
        }
        if let Some(machine) = &self.machine {
            out.insert("machine".into(), machine.clone());
        }
        Value::Object(out)
    }

    fn harness(&self) -> &str {
        self.harness.as_deref().unwrap_or(DEFAULT_HARNESS)
    }

    fn sealed(&self) -> Option<&str> {
        self.secret.as_ref().and_then(Option::as_deref)
    }
}

/// `storedHarness(harness)`.
fn stored_harness(harness: Option<&str>) -> Option<String> {
    harness.filter(|harness| *harness != DEFAULT_HARNESS).map(str::to_owned)
}

/// `storedMachine(settings)`.
fn stored_machine(settings: Option<&Value>) -> Option<Value> {
    let settings = settings.and_then(Value::as_object);
    let field = |key: &str| settings.and_then(|settings| settings.get(key));
    let gpu = field("gpuStatusUrl").and_then(Value::as_str).map(js_trim).filter(|url| !url.is_empty());
    let mut machine = Map::new();
    if let Some(monitored) = field("monitored").filter(|value| !value.is_null()) {
        machine.insert("monitored".into(), monitored.clone());
    }
    if let Some(gpu) = gpu {
        machine.insert("gpuStatusUrl".into(), Value::from(gpu));
        if field("gpuStatusUsesKey").is_some_and(|uses| uses.as_bool() == Some(true)) {
            machine.insert("gpuStatusUsesKey".into(), Value::Bool(true));
        }
    }
    (!machine.is_empty()).then_some(Value::Object(machine))
}

#[derive(Debug, Clone)]
struct Entry {
    stored: Stored,
    secret: Option<Secret>,
}

struct State {
    entries: Vec<Entry>,
    read_only: bool,
}

/// `CustomProviderStore`.
pub struct CustomProviderStore {
    path: PathBuf,
    cipher: Mutex<Box<dyn Cipher>>,
    state: Mutex<State>,
    writes: Mutex<()>,
}

fn keeps_saved_headers(input: &[Header<Option<String>>], saved: &[Header]) -> bool {
    input.len() == saved.len() && input.iter().zip(saved).all(|(header, saved)| header.value.is_none() && header.name == saved.name)
}

fn merge_headers(input: &[Header<Option<String>>], saved: &[Header]) -> Result<Vec<Header>> {
    input
        .iter()
        .map(|header| {
            let value = header.value.clone().or_else(|| saved.iter().find(|entry| entry.name == header.name).map(|entry| entry.value.clone()));
            match value {
                Some(value) => Ok(Header { name: header.name.clone(), value }),
                None => Err(Failure::text_with("error.provider.headerValueMissing", &[("name", header.name.clone())])),
            }
        })
        .collect()
}

struct CheckedUpdate {
    index: usize,
    keep_headers: bool,
    headers: Vec<Header>,
}

impl CustomProviderStore {
    pub fn new(path: PathBuf, cipher: Box<dyn Cipher>) -> Self {
        Self {
            path,
            cipher: Mutex::new(cipher),
            state: Mutex::new(State { entries: Vec::new(), read_only: false }),
            writes: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cipher(&self) -> MutexGuard<'_, Box<dyn Cipher>> {
        self.cipher.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `load()`: a file that does not parse makes the store read-only (and empty); it is never overwritten.
    pub fn load(&self) -> Result<()> {
        let contents = match std::fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Failure::io(&error, "open", Some(&self.path))),
        };
        let parsed = serde_json::from_str::<Value>(&contents).ok().and_then(|file| {
            let object = file.as_object()?;
            if object.get("version").and_then(Value::as_f64) != Some(1.0) {
                return None;
            }
            object.get("providers")?.as_array()?.iter().map(Stored::parse).collect::<Option<Vec<_>>>()
        });
        let mut state = self.lock();
        match parsed {
            None => {
                state.read_only = true;
                state.entries = Vec::new();
            }
            Some(stored) => {
                state.read_only = false;
                state.entries = stored.into_iter().map(|stored| Entry { secret: self.open_secret(stored.sealed()), stored }).collect();
            }
        }
        Ok(())
    }

    /// `list()`: the `CustomProviderSummary` list (no secrets).
    pub fn list(&self) -> Value {
        Value::Array(self.lock().entries.iter().map(summary).collect())
    }

    /// `configs()`: `CustomProviderConfig` (with the key and headers) for the agent harnesses.
    pub fn configs(&self) -> Vec<Value> {
        self.lock()
            .entries
            .iter()
            .map(|Entry { stored, secret }| {
                json!({
                    "id": stored.id,
                    "name": stored.name,
                    "baseUrl": stored.base_url,
                    "apiKey": secret.as_ref().and_then(|secret| secret.api_key.clone()),
                    "models": stored.models.iter().map(Model::to_json).collect::<Vec<_>>(),
                    "headers": secret.as_ref().map_or(Value::Array(Vec::new()), |secret| headers_json(&secret.headers)),
                    "harness": stored.harness(),
                })
            })
            .collect()
    }

    /// `localServers()`: `LocalModelServerEntry` list.
    pub fn local_servers(&self) -> Vec<Value> {
        self.lock()
            .entries
            .iter()
            .map(|Entry { stored, secret }| {
                json!({
                    "id": stored.id,
                    "name": stored.name,
                    "baseUrl": stored.base_url,
                    "apiKey": secret.as_ref().and_then(|secret| secret.api_key.clone()),
                    "headers": secret.as_ref().map_or(Value::Array(Vec::new()), |secret| headers_json(&secret.headers)),
                    "settings": stored.machine.clone().unwrap_or_else(|| Value::Object(Map::new())),
                })
            })
            .collect()
    }

    /// The harness of a saved endpoint.
    pub fn harness_of(&self, id: &str) -> Option<String> {
        self.lock().entries.iter().find(|entry| entry.stored.id == id).map(|entry| entry.stored.harness().to_owned())
    }

    /// The saved models of an endpoint.
    pub fn models_of(&self, id: &str) -> Option<Vec<Model>> {
        self.lock().entries.iter().find(|entry| entry.stored.id == id).map(|entry| entry.stored.models.clone())
    }

    /// `setLocalServerSettings(id, settings)`.
    pub fn set_local_server_settings(&self, id: &str, settings: &Value) -> Result<Value> {
        self.mutate(|entries| {
            let index = entries.iter().position(|entry| entry.stored.id == id).ok_or_else(|| Failure::text("error.provider.endpointNotSaved"))?;
            let mut next = entries.to_vec();
            next[index].stored.machine = stored_machine(Some(settings));
            Ok(Some(next))
        })
    }

    fn seal(&self, secret: &Secret) -> Result<String> {
        use base64::Engine;
        let sealed = self.cipher().encrypt(&secret.to_json().to_string()).map_err(|error| Failure::message(error.message))?;
        Ok(base64::engine::general_purpose::STANDARD.encode(sealed))
    }

    fn can_persist(&self) -> bool {
        self.cipher().can_persist()
    }

    /// `save(input)`.
    pub fn save(&self, input: &SaveInput) -> Result<Value> {
        self.mutate(|entries| {
            if entries.iter().any(|entry| entry.stored.id == input.id) {
                return Err(Failure::text("error.provider.endpointDuplicate"));
            }
            let api_key = input.api_key.clone().filter(|key| !key.is_empty());
            let secret = (api_key.is_some() || !input.headers.is_empty()).then(|| Secret { api_key, headers: input.headers.clone() });
            if secret.is_some() && !self.can_persist() {
                return Err(Failure::text("error.provider.endpointNoSecureStorage"));
            }
            let sealed = secret.as_ref().map(|secret| self.seal(secret)).transpose()?;
            let mut next = entries.to_vec();
            next.push(Entry {
                stored: Stored {
                    id: input.id.clone(),
                    name: input.name.clone(),
                    base_url: input.base_url.clone(),
                    models: input.models.clone(),
                    secret: Some(sealed),
                    harness: stored_harness(input.harness.as_deref()),
                    machine: None,
                },
                secret,
            });
            Ok(Some(next))
        })
    }

    /// `update(input)`.
    pub fn update(&self, input: &UpdateInput) -> Result<Value> {
        self.mutate(|entries| {
            let CheckedUpdate { index, keep_headers, headers } = check_update(entries, input)?;
            let current = &entries[index];
            let keep_key = input.api_key.is_none();
            let mut sealed = current.stored.sealed().map(str::to_owned);
            let mut secret = current.secret.clone();
            if !keep_key || !keep_headers {
                let api_key = if keep_key {
                    current.secret.as_ref().and_then(|secret| secret.api_key.clone())
                } else {
                    input.api_key.clone().filter(|key| !key.is_empty())
                };
                secret = (api_key.as_deref().is_some_and(|key| !key.is_empty()) || !headers.is_empty()).then_some(Secret { api_key, headers });
                if secret.is_some() && !self.can_persist() {
                    return Err(Failure::text("error.provider.endpointNoSecureStorage"));
                }
                sealed = secret.as_ref().map(|secret| self.seal(secret)).transpose()?;
            }
            let next_entry = Entry {
                stored: Stored {
                    id: current.stored.id.clone(),
                    name: input.name.clone(),
                    base_url: input.base_url.clone(),
                    models: input.models.clone(),
                    secret: Some(sealed),
                    harness: stored_harness(input.harness.as_deref().or(current.stored.harness.as_deref())),
                    machine: stored_machine(current.stored.machine.as_ref()),
                },
                secret,
            };
            let mut next = entries.to_vec();
            next[index] = next_entry;
            Ok(Some(next))
        })
    }

    /// `checkUpdate(input)`: the checks of `update` before the agent service holds the harness.
    pub fn check_update(&self, input: &UpdateInput) -> Result<()> {
        let state = self.lock();
        if state.read_only {
            return Err(Failure::text("error.provider.endpointsReadOnly"));
        }
        let CheckedUpdate { index, keep_headers, headers } = check_update(&state.entries, input)?;
        let current = &state.entries[index];
        let replaces_secret = input.api_key.is_some() || !keep_headers;
        if replaces_secret && !self.can_persist() {
            let api_key = input.api_key.clone().or_else(|| current.secret.as_ref().and_then(|secret| secret.api_key.clone()));
            if api_key.is_some_and(|key| !key.is_empty()) || !headers.is_empty() {
                return Err(Failure::text("error.provider.endpointNoSecureStorage"));
            }
        }
        Ok(())
    }

    /// `remove(id)`.
    pub fn remove(&self, id: &str) -> Result<Value> {
        self.mutate(|entries| {
            let remaining: Vec<Entry> = entries.iter().filter(|entry| entry.stored.id != id).cloned().collect();
            Ok((remaining.len() != entries.len()).then_some(remaining))
        })
    }

    /// `#mutate(build)`: one change at a time; the file is written before the change shows.
    fn mutate(&self, build: impl FnOnce(&[Entry]) -> Result<Option<Vec<Entry>>>) -> Result<Value> {
        let _write = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let (read_only, entries) = {
            let state = self.lock();
            (state.read_only, state.entries.clone())
        };
        if read_only {
            return Err(Failure::text("error.provider.endpointsReadOnly"));
        }
        if let Some(next) = build(&entries)? {
            let providers: Vec<Value> = next.iter().map(|entry| entry.stored.to_json()).collect();
            let content = format!("{}\n", json!({ "version": 1, "providers": providers }));
            codebot_services::fsutil::write_atomically(&self.path, &content, true)
                .map_err(|error| Failure::io(&error, "open", Some(&self.path)))?;
            self.lock().entries = next;
        }
        Ok(self.list())
    }

    /// `#openSecret(sealed)`: `None` when there is no secret or it cannot be read.
    fn open_secret(&self, sealed: Option<&str>) -> Option<Secret> {
        let sealed = sealed.filter(|sealed| !sealed.is_empty())?;
        let bytes = crate::credentials::decode_base64(sealed)?;
        let text = self.cipher().decrypt(&bytes).ok()?;
        let parsed: Value = serde_json::from_str(&text).ok()?;
        let object = parsed.as_object()?;
        let api_key = match object.get("apiKey") {
            None | Some(Value::Null) => None,
            Some(Value::String(key)) => Some(key.clone()).filter(|key| !key.is_empty()),
            Some(_) => return None,
        };
        let headers = match object.get("headers") {
            None => Vec::new(),
            Some(list) => list
                .as_array()?
                .iter()
                .map(|header| {
                    let header = header.as_object()?;
                    Some(Header { name: header.get("name")?.as_str()?.to_owned(), value: header.get("value")?.as_str()?.to_owned() })
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Secret { api_key, headers })
    }
}

fn summary(Entry { stored, secret }: &Entry) -> Value {
    json!({
        "id": stored.id,
        "name": stored.name,
        "baseUrl": stored.base_url,
        "hasApiKey": secret.as_ref().is_some_and(|secret| secret.api_key.as_deref().is_some_and(|key| !key.is_empty())),
        "headerNames": secret.as_ref().map_or(Vec::new(), |secret| secret.headers.iter().map(|header| header.name.clone()).collect()),
        "models": stored.models.iter().map(Model::to_json).collect::<Vec<_>>(),
        "harness": stored.harness(),
    })
}

/// `#checkUpdate(input)`.
fn check_update(entries: &[Entry], input: &UpdateInput) -> Result<CheckedUpdate> {
    let index = entries.iter().position(|entry| entry.stored.id == input.id).ok_or_else(|| Failure::text("error.provider.endpointNotSaved"))?;
    let current = &entries[index];
    let saved: &[Header] = current.secret.as_ref().map_or(&[], |secret| &secret.headers);
    let keep_key = input.api_key.is_none();
    let keep_headers = input.headers.as_deref().is_none_or(|headers| keeps_saved_headers(headers, saved));
    let unreadable = current.stored.sealed().is_some_and(|sealed| !sealed.is_empty()) && current.secret.is_none();
    if keep_key != keep_headers && unreadable {
        return Err(Failure::text("error.provider.endpointSecretUnreadable"));
    }
    let headers = if keep_headers { saved.to_vec() } else { merge_headers(input.headers.as_deref().unwrap_or_default(), saved)? };
    let kept_secret = (keep_key && current.secret.as_ref().is_some_and(|secret| secret.api_key.as_deref().is_some_and(|key| !key.is_empty())))
        || (keep_headers && !saved.is_empty())
        || (!keep_headers && input.headers.as_deref().unwrap_or_default().iter().any(|header| header.value.is_none()))
        || (keep_key && keep_headers && unreadable);
    if kept_secret && !same_origin(&current.stored.base_url, &input.base_url) {
        return Err(Failure::text("error.provider.endpointKeyForNewAddress"));
    }
    Ok(CheckedUpdate { index, keep_headers, headers })
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_services::FakeCipher;

    fn store(folder: &std::path::Path, persist: bool) -> CustomProviderStore {
        CustomProviderStore::new(folder.join(CUSTOM_PROVIDERS_FILE), Box::new(FakeCipher { persist }))
    }

    fn save_input() -> SaveInput {
        parse_save(&json!({
            "id": "lab",
            "name": "Lab",
            "baseUrl": "http://127.0.0.1:11434/v1",
            "apiKey": "  sk-lab  ",
            "models": [{ "id": "qwen3:8b", "name": "Qwen", "contextWindow": 32768 }],
            "headers": [{ "name": "X-Team", "value": "one" }],
            "harness": "pi"
        }))
        .unwrap()
    }

    #[test]
    fn inputs_follow_the_typescript_checks() {
        let input = save_input();
        assert_eq!(input.api_key.as_deref(), Some("sk-lab"));
        assert_eq!(parse_save(&json!({ "id": "codex" })).unwrap_err().message, crate::texts::text("error.provider.idInvalid"));
        assert_eq!(parse_save(&json!({ "id": "pi" })).unwrap_err().message, crate::texts::text("error.provider.idInvalid"));
        assert_eq!(parse_save(&json!({ "id": "lab", "name": " " })).unwrap_err().message, "Display name is required.");
        let bad_url = json!({ "id": "lab", "name": "Lab", "baseUrl": "ftp://x" });
        assert_eq!(parse_save(&bad_url).unwrap_err().message, crate::texts::text("error.provider.baseUrlProtocol"));
        let credentials = json!({ "id": "lab", "name": "Lab", "baseUrl": "http://a:b@x" });
        assert_eq!(parse_save(&credentials).unwrap_err().message, crate::texts::text("error.provider.baseUrlCredentials"));
        assert_eq!(composed_model_id("lab", "a b"), "lab/a b");
        assert_eq!(composed_model_id("lab", "a@b"), "lab/a=40b");
        let update = json!({ "id": "lab", "name": "Lab", "baseUrl": "http://x", "models": [{ "id": "m", "name": "M" }], "apiKey": null });
        assert_eq!(parse_update(&update).unwrap_err().message, "The API key is not text.");
        assert!(!is_model_efforts(&json!(["high", "low"])));
        assert!(is_model_efforts(&json!([])));
    }

    #[test]
    fn endpoints_are_saved_updated_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let endpoints = store(folder.path(), true);
        endpoints.load().unwrap();
        let listed = endpoints.save(&save_input()).unwrap();
        assert_eq!(
            listed,
            json!([{ "id": "lab", "name": "Lab", "baseUrl": "http://127.0.0.1:11434/v1", "hasApiKey": true, "headerNames": ["X-Team"],
                "models": [{ "id": "qwen3:8b", "name": "Qwen", "contextWindow": 32768 }], "harness": "pi" }])
        );
        assert_eq!(endpoints.save(&save_input()).unwrap_err().message, crate::texts::text("error.provider.endpointDuplicate"));
        let reread = store(folder.path(), true);
        reread.load().unwrap();
        assert_eq!(reread.configs()[0]["apiKey"], "sk-lab");
        let moved = parse_update(&json!({ "id": "lab", "name": "Lab", "baseUrl": "http://10.0.0.2/v1", "models": [{ "id": "m", "name": "M" }] })).unwrap();
        assert_eq!(reread.check_update(&moved).unwrap_err().message, crate::texts::text("error.provider.endpointKeyForNewAddress"));
        let renamed = parse_update(&json!({ "id": "lab", "name": "Lab 2", "baseUrl": "http://127.0.0.1:11434/v1", "models": [{ "id": "m", "name": "M" }],
            "headers": [{ "name": "X-Team", "value": null }] })).unwrap();
        reread.check_update(&renamed).unwrap();
        let listed = reread.update(&renamed).unwrap();
        assert_eq!(listed[0]["name"], "Lab 2");
        assert_eq!(reread.configs()[0]["headers"], json!([{ "name": "X-Team", "value": "one" }]));
        assert_eq!(reread.remove("lab").unwrap(), json!([]));
        let text = std::fs::read_to_string(folder.path().join(CUSTOM_PROVIDERS_FILE)).unwrap();
        assert_eq!(text, "{\"version\":1,\"providers\":[]}\n");
        std::fs::write(folder.path().join(CUSTOM_PROVIDERS_FILE), "{").unwrap();
        reread.load().unwrap();
        assert_eq!(reread.remove("x").unwrap_err().message, crate::texts::text("error.provider.endpointsReadOnly"));
        let no_storage = store(tempfile::tempdir().unwrap().path(), false);
        assert_eq!(no_storage.save(&save_input()).unwrap_err().message, crate::texts::text("error.provider.endpointNoSecureStorage"));
    }
}
