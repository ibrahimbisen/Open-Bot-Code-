//! The variables of a provider and the setup of each provider instance (an account of a provider):
//! `providerEnvironmentControl` (src/main/provider-environment-store.ts, `codebot-provider-environment-v1.json`) and
//! `providerInstanceControl` (src/main/provider-instance-store.ts, `codebot-provider-instances-v1.json`). A sensitive
//! value is kept in the provider credential store (`codebot:provider-env:<provider>:<name>` and
//! `codebot:provider-env:<provider>@<account>:<name>`), the file keeps only its name. Also the payload decoders of
//! host-admin-handlers.ts and ipc-provider-instances.ts and the answer decoders of the team protocol.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use codebot_app_services::{AppServices, RemoteServers};
use serde_json::{Map, Value, json};

use crate::HostAdmin;
use crate::fail::{Failure, Outcome};
use crate::handlers::blocking;
use crate::identity::js_space;
use crate::ports::{ProviderSecrets, SecretsFailure};
use crate::remote::{self, capability as cap, route};
use crate::store::{Kind, Store};
use crate::texts::{self, fill};
use crate::values::{js_length, one_of, record};

pub const ENVIRONMENT_FILE: &str = "codebot-provider-environment-v1.json";
pub const INSTANCE_FILE: &str = "codebot-provider-instances-v1.json";

/// `PROVIDER_ENVIRONMENT_PROVIDERS`.
pub const ENVIRONMENT_PROVIDERS: [&str; 3] = ["claude", "codex", "antigravity"];
/// `PROVIDER_INSTANCE_PROVIDERS`.
pub const INSTANCE_PROVIDERS: [&str; 4] = ["claude", "codex", "grok", "antigravity"];
/// `PROVIDER_INSTANCE_ARGUMENT_PROVIDERS`.
const ARGUMENT_PROVIDERS: [&str; 2] = ["claude", "codex"];

/// `PROVIDER_ENVIRONMENT_LIMITS` and `PROVIDER_INSTANCE_LIMITS`.
pub const VARIABLES_LIMIT: usize = 32;
pub const NAME_LIMIT: usize = 128;
pub const VALUE_LIMIT: usize = 8_192;
pub const CLI_PATH_LIMIT: usize = 4_096;
pub const LAUNCH_ARGUMENTS_LIMIT: usize = 32;
pub const LAUNCH_ARGUMENT_LIMIT: usize = 1_024;
/// `PROVIDER_ACCOUNT_LABEL_MAX_LENGTH`.
pub const LABEL_LIMIT: usize = 60;

const COMMON_RESERVED: [&str; 4] = ["PATH", "HOME", "NODE_OPTIONS", "CODEBOT_AGENT_PROCESS"];

/// `PROVIDER_ENVIRONMENT_RESERVED_NAMES` and `INSTANCE_RESERVED_NAMES` (the same for the providers of both).
fn reserved(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" => &["CLAUDE_CONFIG_DIR"],
        "codex" => &["CODEX_HOME"],
        "grok" => &["GROK_HOME"],
        "antigravity" => &["GEMINI_HOME", "WSL_DISTRO_NAME"],
        _ => &[],
    }
}

/// `agentProviderName(provider)` of the instance providers.
fn provider_name(provider: &str) -> &str {
    match provider {
        "codex" => "ChatGPT",
        "claude" => "Claude",
        "grok" => "Grok",
        "antigravity" => "Gemini",
        other => other,
    }
}

/// `PROVIDER_ENVIRONMENT_NAME_PATTERN`: `^[A-Za-z_][A-Za-z0-9_]*$`.
fn is_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `isProviderAccountId`: `^(?:default|a[0-9a-f]{16})$`.
pub fn is_account_id(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        id == "default"
            || (id.len() == 17
                && id.starts_with('a')
                && id[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    })
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(js_space)
}

/// `providerEnvironmentProblem` and `providerInstanceVariableProblem`: the catalog text of the problem.
fn problem(provider: &str, name: &str, names: &[String]) -> Option<&'static str> {
    let trimmed = js_trim(name);
    if !is_variable_name(trimmed) || js_length(trimmed) > NAME_LIMIT {
        return Some(texts::ENV_NAME_INVALID);
    }
    if COMMON_RESERVED.contains(&trimmed) || reserved(provider).contains(&trimmed) {
        return Some(texts::ENV_NAME_RESERVED);
    }
    if names.iter().filter(|other| *other == trimmed).count() > 1 {
        return Some(texts::ENV_NAME_DUPLICATE);
    }
    None
}

/// A stored variable (`StoredVariable`): its name, whether it is sensitive and, when it is not, its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub name: String,
    pub sensitive: bool,
    pub value: Option<String>,
}

impl Stored {
    fn decode(value: &Value) -> Option<Self> {
        let fields = record(value)?;
        let name = fields.get("name")?.as_str()?;
        let sensitive = fields.get("sensitive")?.as_bool()?;
        if !is_variable_name(name) {
            return None;
        }
        if sensitive {
            return Some(Self { name: name.to_owned(), sensitive, value: None });
        }
        let value = fields.get("value")?.as_str()?;
        Some(Self { name: name.to_owned(), sensitive, value: Some(value.to_owned()) })
    }

    fn file(&self) -> Value {
        if self.sensitive {
            json!({ "name": self.name, "sensitive": true })
        } else {
            json!({ "name": self.name, "sensitive": false, "value": self.value.clone().unwrap_or_default() })
        }
    }
}

fn stored_list(value: Option<&Value>) -> Vec<Stored> {
    value.and_then(Value::as_array).map(|list| list.iter().filter_map(Stored::decode).collect()).unwrap_or_default()
}

/// A variable of an update (`ProviderEnvironmentVariableInput`): `value` `None` keeps the saved sensitive value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    pub value: Option<String>,
    pub sensitive: bool,
}

impl Input {
    fn wire(&self) -> Value {
        json!({ "name": self.name, "value": self.value, "sensitive": self.sensitive })
    }
}

/// A checked variable: the trimmed name.
struct Checked {
    name: String,
    sensitive: bool,
    value: Option<String>,
}

impl Checked {
    fn stored(&self) -> Stored {
        Stored {
            name: self.name.clone(),
            sensitive: self.sensitive,
            value: (!self.sensitive).then(|| self.value.clone().unwrap_or_default()),
        }
    }
}

/// `checked(update, previous, secret)` of both files (the variables part): the first problem refuses the update.
fn checked_variables(
    refused: &str,
    provider: &str,
    variables: &[Input],
    previous: &[Stored],
    secret: impl Fn(&str) -> Option<String>,
) -> Outcome<Vec<Checked>> {
    if variables.len() > VARIABLES_LIMIT {
        return Err(Failure::refused(refused, fill(texts::ENV_TOO_MANY, &[("limit", "32")])));
    }
    let names: Vec<String> = variables.iter().map(|variable| js_trim(&variable.name).to_owned()).collect();
    let mut checked = Vec::with_capacity(variables.len());
    for (variable, name) in variables.iter().zip(&names) {
        if let Some(text) = problem(provider, name, &names) {
            return Err(Failure::refused(refused, fill(text, &[("name", name)])));
        }
        if variable.value.as_deref().is_some_and(|value| js_length(value) > VALUE_LIMIT) {
            return Err(Failure::refused(refused, fill(texts::ENV_VALUE_TOO_LONG, &[("name", name)])));
        }
        if variable.value.is_none() {
            let kept = variable.sensitive
                && previous.iter().any(|item| item.name == *name && item.sensitive)
                && secret(name).is_some();
            if !kept {
                return Err(Failure::refused(refused, fill(texts::ENV_VALUE_MISSING, &[("name", name)])));
            }
        }
        checked.push(Checked { name: name.clone(), sensitive: variable.sensitive, value: variable.value.clone() });
    }
    Ok(checked)
}

/// The variables as the renderer sees them (`ProviderEnvironmentVariable[]`): a sensitive value is never sent, only
/// whether one is stored.
fn shown(list: &[Stored], secret: impl Fn(&str) -> Option<String>) -> Vec<Value> {
    list.iter()
        .map(|variable| {
            if variable.sensitive {
                json!({ "name": variable.name, "value": "", "sensitive": true, "stored": secret(&variable.name).is_some() })
            } else {
                json!({ "name": variable.name, "value": variable.value.clone().unwrap_or_default(), "sensitive": false, "stored": false })
            }
        })
        .collect()
}

/// The values for the process (`Record<string, string>`); a sensitive value that is not stored is left out.
fn resolved(list: &[Stored], secret: impl Fn(&str) -> Option<String>) -> Map<String, Value> {
    let mut environment = Map::new();
    for variable in list {
        let value = if variable.sensitive { secret(&variable.name) } else { Some(variable.value.clone().unwrap_or_default()) };
        if let Some(value) = value {
            environment.insert(variable.name.clone(), Value::String(value));
        }
    }
    environment
}

/// `failSecrets`: a credential file that is too large refuses the update; another failure is its cause.
fn secrets_failure(refused: &str, failure: SecretsFailure) -> Failure {
    match failure {
        SecretsFailure::TooLarge => Failure::refused(refused, texts::ENV_SECRETS_TOO_LARGE),
        SecretsFailure::Failed(failure) => failure,
    }
}

/// Without a credential store, values to delete would stay in no store that the app can reach later: the change is
/// refused (`error.app.notReady`) before the file is written.
fn deletable(secrets: &Arc<dyn ProviderSecrets>, removed: &[(String, Option<String>)]) -> Outcome<()> {
    if removed.is_empty() || secrets.installed() {
        return Ok(());
    }
    Err(Failure::text(texts::NOT_READY))
}

async fn set_secrets(secrets: &Arc<dyn ProviderSecrets>, refused: &'static str, changes: Vec<(String, Option<String>)>) -> Outcome<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let secrets = Arc::clone(secrets);
    blocking(move || secrets.set_secrets(&changes).map_err(|failure| secrets_failure(refused, failure))).await
}

fn secret_of(secrets: &Arc<dyn ProviderSecrets>, name: &str) -> Option<String> {
    secrets.secret(name)
}

// Provider variables.

pub static ENVIRONMENT: Kind = Kind {
    file: ENVIRONMENT_FILE,
    default: || json!({ "providers": {} }),
    decode: |parsed| {
        let fields = record(parsed)?;
        if fields.get("version").and_then(Value::as_f64) != Some(1.0) {
            return None;
        }
        let providers = record(fields.get("providers")?)?;
        let mut decoded = Map::new();
        for (provider, list) in providers {
            if !ENVIRONMENT_PROVIDERS.contains(&provider.as_str()) || !list.is_array() {
                continue;
            }
            let list: Vec<Value> = stored_list(Some(list)).iter().map(Stored::file).collect();
            decoded.insert(provider.clone(), Value::Array(list));
        }
        Some(json!({ "providers": decoded }))
    },
};

/// `providerEnvironmentSecret(provider, name)`.
pub fn environment_secret(provider: &str, name: &str) -> String {
    format!("codebot:provider-env:{provider}:{name}")
}

/// `ProviderEnvironmentUpdate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentUpdate {
    pub provider: String,
    pub variables: Vec<Input>,
}

impl EnvironmentUpdate {
    fn wire(&self) -> Value {
        json!({ "provider": self.provider, "variables": self.variables.iter().map(Input::wire).collect::<Vec<_>>() })
    }
}

/// `parseProviderEnvironmentProvider`.
pub fn parse_environment_provider(value: &Value) -> Outcome<String> {
    one_of(&ENVIRONMENT_PROVIDERS, value)
        .map(str::to_owned)
        .ok_or_else(|| Failure::invalid("A provider with variables is required."))
}

/// `parseProviderEnvironmentUpdate` (host-admin-handlers.ts).
pub fn parse_environment_update(value: &Value) -> Outcome<EnvironmentUpdate> {
    let invalid = || Failure::invalid("Invalid provider variables.");
    let fields = record(value).ok_or_else(invalid)?;
    let Some(Value::Array(items)) = fields.get("variables") else { return Err(invalid()) };
    if items.len() > VARIABLES_LIMIT {
        return Err(invalid());
    }
    let provider = parse_environment_provider(fields.get("provider").unwrap_or(&Value::Null))?;
    let mut variables = Vec::with_capacity(items.len());
    for item in items {
        let item = record(item).ok_or_else(invalid)?;
        let name = item.get("name").and_then(Value::as_str).filter(|name| js_length(name) <= NAME_LIMIT).ok_or_else(invalid)?;
        let sensitive = item.get("sensitive").and_then(Value::as_bool).ok_or_else(invalid)?;
        let value = match item.get("value") {
            Some(Value::Null) => None,
            Some(Value::String(text)) if js_length(text) <= VALUE_LIMIT => Some(text.clone()),
            _ => return Err(invalid()),
        };
        variables.push(Input { name: name.to_owned(), value, sensitive });
    }
    Ok(EnvironmentUpdate { provider, variables })
}

/// One read variable of an answer: `name`, `value`, `sensitive`, `stored`, in these limits.
fn read_variable(value: &Value) -> Option<Value> {
    let item = record(value)?;
    let name = item.get("name")?.as_str().filter(|name| js_length(name) <= NAME_LIMIT)?;
    let text = item.get("value")?.as_str().filter(|text| js_length(text) <= VALUE_LIMIT)?;
    let sensitive = item.get("sensitive")?.as_bool()?;
    let stored = item.get("stored")?.as_bool()?;
    Some(json!({ "name": name, "value": text, "sensitive": sensitive, "stored": stored }))
}

/// `decodeProviderEnvironmentResponse` (provider-environment-v1.ts).
pub fn decode_environment(value: &Value) -> Result<Value, String> {
    let message = "Invalid provider environment.";
    let fields = record(value).ok_or(message)?;
    let provider = fields.get("provider").and_then(|p| one_of(&ENVIRONMENT_PROVIDERS, p)).ok_or(message)?;
    let Some(Value::Array(items)) = fields.get("variables") else { return Err(message.into()) };
    if items.len() > VARIABLES_LIMIT {
        return Err(message.into());
    }
    let variables = items.iter().map(read_variable).collect::<Option<Vec<_>>>().ok_or(message)?;
    Ok(json!({ "provider": provider, "variables": variables }))
}

/// `providerEnvironmentControl`.
pub struct ProviderEnvironment {
    store: Arc<Store>,
    changes: tokio::sync::Mutex<()>,
}

impl ProviderEnvironment {
    pub fn new(folder: &std::path::Path) -> Self {
        Self { store: Arc::new(Store::new(&ENVIRONMENT, folder)), changes: tokio::sync::Mutex::new(()) }
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// `stored(provider)` (blocking).
    fn stored(&self, provider: &str) -> Outcome<Vec<Stored>> {
        Ok(stored_list(self.store.get()?.get("providers").and_then(|providers| providers.get(provider))))
    }

    /// `get(provider)` (blocking).
    pub fn get(&self, provider: &str, secrets: &Arc<dyn ProviderSecrets>) -> Outcome<Value> {
        let list = self.stored(provider)?;
        let variables = shown(&list, |name| secret_of(secrets, &environment_secret(provider, name)));
        Ok(json!({ "provider": provider, "variables": variables }))
    }

    /// `resolve(provider)`: the variables for the provider's process (blocking).
    pub fn resolve(&self, provider: &str, secrets: &Arc<dyn ProviderSecrets>) -> Outcome<Map<String, Value>> {
        let list = self.stored(provider)?;
        Ok(resolved(&list, |name| secret_of(secrets, &environment_secret(provider, name))))
    }

    /// `set(update)`: one change at a time. The new sensitive values are stored first, then the file, then the values
    /// of removed sensitive variables are deleted; when the variables for the process changed, the provider restarts
    /// (`changed(provider)`).
    pub async fn set(&self, update: EnvironmentUpdate, secrets: &Arc<dyn ProviderSecrets>, services: &AppServices) -> Outcome<Value> {
        const REFUSED: &str = "ProviderEnvironmentRefused";
        let _one_at_a_time = self.changes.lock().await;
        let provider = update.provider.clone();
        let store = Arc::clone(&self.store);
        let (before, previous) = {
            let (provider, secrets) = (provider.clone(), Arc::clone(secrets));
            let this = Self { store: Arc::clone(&store), changes: tokio::sync::Mutex::new(()) };
            blocking(move || Ok((this.resolve(&provider, &secrets)?, this.stored(&provider)?))).await?
        };
        let next = {
            let (provider, secrets, previous) = (provider.clone(), Arc::clone(secrets), previous.clone());
            blocking(move || {
                checked_variables(REFUSED, &provider, &update.variables, &previous, |name| {
                    secret_of(&secrets, &environment_secret(&provider, name))
                })
            })
            .await?
        };
        let keep: Vec<&str> = next.iter().filter(|variable| variable.sensitive).map(|variable| variable.name.as_str()).collect();
        let removed: Vec<(String, Option<String>)> = previous
            .iter()
            .filter(|variable| variable.sensitive && !keep.contains(&variable.name.as_str()))
            .map(|variable| (environment_secret(&provider, &variable.name), None))
            .collect();
        deletable(secrets, &removed)?;
        let written: Vec<(String, Option<String>)> = next
            .iter()
            .filter(|variable| variable.sensitive && variable.value.is_some())
            .map(|variable| (environment_secret(&provider, &variable.name), variable.value.clone()))
            .collect();
        set_secrets(secrets, REFUSED, written).await?;
        let list: Vec<Value> = next.iter().map(|variable| variable.stored().file()).collect();
        {
            let (store, provider) = (Arc::clone(&store), provider.clone());
            blocking(move || {
                store
                    .update(|current| {
                        let mut providers = current.get("providers").and_then(Value::as_object).cloned().unwrap_or_default();
                        providers.insert(provider, Value::Array(list));
                        json!({ "providers": providers })
                    })
                    .map_err(|failure| Failure::wrapped("PreferenceFileFailure", failure))
            })
            .await?;
        }
        set_secrets(secrets, REFUSED, removed).await?;
        let this = Self { store: Arc::clone(&store), changes: tokio::sync::Mutex::new(()) };
        let (after, answer) = {
            let (provider, secrets) = (provider.clone(), Arc::clone(secrets));
            blocking(move || Ok((this.resolve(&provider, &secrets)?, this.get(&provider, &secrets)?))).await?
        };
        if serde_json::to_string(&before).ok() != serde_json::to_string(&after).ok() {
            let agents = services.agents();
            let _ = agents.provider_spawn_settings_changed(&provider).await;
            agents.notify_provider_settings_changed().await;
        }
        Ok(answer)
    }
}

// Provider instances.

/// `validKey(key)`: `<provider>:<account id>`.
fn valid_instance_key(key: &str) -> bool {
    let mut parts = key.split(':');
    let (Some(provider), Some(account)) = (parts.next(), parts.next()) else { return false };
    parts.next().is_none() && INSTANCE_PROVIDERS.contains(&provider) && is_account_id(&Value::String(account.to_owned()))
}

/// A stored instance (`StoredInstance`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub variables: Vec<Stored>,
    pub cli_path: Option<String>,
    pub launch_arguments: Vec<String>,
}

impl Instance {
    fn decode(value: &Value) -> Option<Self> {
        let fields = record(value)?;
        let variables = fields.get("variables")?.as_array()?;
        let arguments = fields.get("launchArguments")?.as_array()?;
        let cli_path = match fields.get("cliPath")? {
            Value::Null => None,
            Value::String(path) => Some(path.clone()),
            _ => return None,
        };
        Some(Self {
            variables: variables.iter().filter_map(Stored::decode).collect(),
            cli_path,
            launch_arguments: arguments.iter().filter_map(|argument| argument.as_str().map(str::to_owned)).collect(),
        })
    }

    fn file(&self) -> Value {
        json!({
            "variables": self.variables.iter().map(Stored::file).collect::<Vec<_>>(),
            "cliPath": self.cli_path,
            "launchArguments": self.launch_arguments,
        })
    }
}

pub static INSTANCES: Kind = Kind {
    file: INSTANCE_FILE,
    default: || json!({ "instances": {} }),
    decode: |parsed| {
        let fields = record(parsed)?;
        if fields.get("version").and_then(Value::as_f64) != Some(1.0) {
            return None;
        }
        let instances = record(fields.get("instances")?)?;
        let mut decoded = Map::new();
        for (key, value) in instances {
            if let Some(instance) = valid_instance_key(key).then(|| Instance::decode(value)).flatten() {
                decoded.insert(key.clone(), instance.file());
            }
        }
        Some(json!({ "instances": decoded }))
    },
};

fn instance_key(provider: &str, account_id: &str) -> String {
    format!("{provider}:{account_id}")
}

/// `providerInstanceSecret(provider, accountId, name)`.
pub fn instance_secret(provider: &str, account_id: &str, name: &str) -> String {
    format!("codebot:provider-env:{provider}@{account_id}:{name}")
}

/// `ProviderInstanceRef`.
pub fn parse_instance_ref(value: &Value) -> Outcome<(String, String)> {
    let invalid = || Failure::invalid("Invalid provider instance.");
    let fields = record(value).ok_or_else(invalid)?;
    let provider = fields.get("provider").and_then(|p| one_of(&INSTANCE_PROVIDERS, p)).ok_or_else(invalid)?;
    let account = fields.get("accountId").filter(|id| is_account_id(id)).and_then(Value::as_str).ok_or_else(invalid)?;
    Ok((provider.to_owned(), account.to_owned()))
}

/// `ProviderInstanceUpdate`. `label`: `None` is `undefined`, `Some(None)` is `null`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceUpdate {
    pub provider: String,
    pub account_id: Option<String>,
    pub label: Option<Option<String>>,
    pub variables: Vec<Input>,
    pub cli_path: Option<String>,
    pub launch_arguments: Vec<String>,
}

impl InstanceUpdate {
    fn wire(&self) -> Value {
        let mut wire = Map::new();
        wire.insert("provider".into(), json!(self.provider));
        wire.insert("accountId".into(), json!(self.account_id));
        if let Some(label) = &self.label {
            wire.insert("label".into(), json!(label));
        }
        wire.insert("variables".into(), Value::Array(self.variables.iter().map(Input::wire).collect()));
        wire.insert("cliPath".into(), json!(self.cli_path));
        wire.insert("launchArguments".into(), json!(self.launch_arguments));
        Value::Object(wire)
    }
}

/// `isLaunchArguments`.
fn launch_arguments(value: Option<&Value>) -> Option<Vec<String>> {
    let list = value?.as_array()?;
    if list.len() > LAUNCH_ARGUMENTS_LIMIT {
        return None;
    }
    list.iter()
        .map(|item| item.as_str().filter(|text| js_length(text) <= LAUNCH_ARGUMENT_LIMIT).map(str::to_owned))
        .collect()
}

/// `value.cliPath === null || (isString(value.cliPath) && value.cliPath.length <= PROVIDER_INSTANCE_LIMITS.cliPath)`.
fn cli_path(value: Option<&Value>) -> Option<Option<String>> {
    match value? {
        Value::Null => Some(None),
        Value::String(path) if js_length(path) <= CLI_PATH_LIMIT => Some(Some(path.clone())),
        _ => None,
    }
}

/// `parseProviderInstanceUpdate`.
pub fn parse_instance_update(value: &Value) -> Outcome<InstanceUpdate> {
    let invalid = || Failure::invalid("Invalid provider instance.");
    let fields = record(value).ok_or_else(invalid)?;
    let provider = fields.get("provider").and_then(|p| one_of(&INSTANCE_PROVIDERS, p)).ok_or_else(invalid)?;
    let account_id = match fields.get("accountId") {
        Some(Value::Null) => None,
        Some(id) if is_account_id(id) => id.as_str().map(str::to_owned),
        _ => return Err(invalid()),
    };
    let Some(Value::Array(items)) = fields.get("variables") else { return Err(invalid()) };
    if items.len() > VARIABLES_LIMIT {
        return Err(invalid());
    }
    let cli_path = cli_path(fields.get("cliPath")).ok_or_else(invalid)?;
    let launch_arguments = launch_arguments(fields.get("launchArguments")).ok_or_else(invalid)?;
    let label = match fields.get("label") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(label)) if js_length(label) <= LABEL_LIMIT => Some(Some(label.clone())),
        Some(_) => return Err(invalid()),
    };
    let mut variables = Vec::with_capacity(items.len());
    for item in items {
        let item = record(item).ok_or_else(invalid)?;
        let name = item.get("name").and_then(Value::as_str).filter(|name| js_length(name) <= NAME_LIMIT).ok_or_else(invalid)?;
        let sensitive = item.get("sensitive").and_then(Value::as_bool).ok_or_else(invalid)?;
        let value = match item.get("value") {
            Some(Value::Null) => None,
            Some(Value::String(text)) if js_length(text) <= VALUE_LIMIT => Some(text.clone()),
            _ => return Err(invalid()),
        };
        variables.push(Input { name: name.to_owned(), value, sensitive });
    }
    Ok(InstanceUpdate { provider: provider.to_owned(), account_id, label, variables, cli_path, launch_arguments })
}

/// `decodeProviderInstanceSetup` (ipc-provider-instances.ts; the answer decoder of provider-instances-v1.ts).
pub fn decode_instance(value: &Value) -> Result<Value, String> {
    let message = "Invalid provider instance.";
    let fields = record(value).ok_or(message)?;
    let provider = fields.get("provider").and_then(|p| one_of(&INSTANCE_PROVIDERS, p)).ok_or(message)?;
    let account = fields.get("accountId").filter(|id| is_account_id(id)).cloned().ok_or(message)?;
    let Some(Value::Array(items)) = fields.get("variables") else { return Err(message.into()) };
    if items.len() > VARIABLES_LIMIT {
        return Err(message.into());
    }
    let variables = items.iter().map(read_variable).collect::<Option<Vec<_>>>().ok_or(message)?;
    let cli_path = cli_path(fields.get("cliPath")).ok_or(message)?;
    let arguments = launch_arguments(fields.get("launchArguments")).ok_or(message)?;
    Ok(json!({
        "provider": provider,
        "accountId": account,
        "variables": variables,
        "cliPath": cli_path,
        "launchArguments": arguments,
    }))
}

/// `path.isAbsolute` of Node for this system.
fn is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        let bytes = path.as_bytes();
        let slash = |b: u8| b == b'/' || b == b'\\';
        bytes.first().copied().is_some_and(slash)
            || (bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && slash(bytes[2]))
    } else {
        path.starts_with('/')
    }
}

/// `checkedCliPath(path)`: an empty path is none; else an absolute path of a file.
fn checked_cli_path(path: Option<&str>) -> Outcome<Option<String>> {
    let trimmed = js_trim(path.unwrap_or(""));
    if trimmed.is_empty() {
        return Ok(None);
    }
    let file = is_absolute(trimmed) && std::fs::metadata(trimmed).is_ok_and(|info| info.is_file());
    if !file {
        let text = fill(texts::INSTANCE_CLI_PATH_INVALID, &[("path", trimmed)]);
        return Err(Failure::refused("ProviderInstanceRefused", text));
    }
    Ok(Some(trimmed.to_owned()))
}

/// `claudeLaunchFlags(list) !== null`: each flag starts with `--` and has a name.
fn claude_flags_valid(list: &[String]) -> bool {
    let mut index = 0;
    while index < list.len() {
        let argument = &list[index];
        if !argument.starts_with("--") || js_length(argument) <= 2 {
            return false;
        }
        let equals = argument.find('=').map(|at| js_length(&argument[..at]));
        if equals.is_some_and(|at| at > 2) {
            index += 1;
            continue;
        }
        if list.get(index + 1).is_some_and(|next| !next.starts_with('-')) {
            index += 1;
        }
        index += 1;
    }
    true
}

/// `checkedArguments(provider, launchArguments)`.
fn checked_arguments(provider: &str, arguments: &[String]) -> Outcome<Vec<String>> {
    const REFUSED: &str = "ProviderInstanceRefused";
    let list: Vec<String> =
        arguments.iter().map(|argument| js_trim(argument).to_owned()).filter(|argument| !argument.is_empty()).collect();
    if list.is_empty() {
        return Ok(list);
    }
    if !ARGUMENT_PROVIDERS.contains(&provider) {
        let text = fill(texts::INSTANCE_ARGUMENTS_UNSUPPORTED, &[("provider", provider_name(provider))]);
        return Err(Failure::refused(REFUSED, text));
    }
    if list.len() > LAUNCH_ARGUMENTS_LIMIT {
        return Err(Failure::refused(REFUSED, fill(texts::INSTANCE_ARGUMENTS_TOO_MANY, &[("limit", "32")])));
    }
    let bad = |argument: &String| js_length(argument) > LAUNCH_ARGUMENT_LIMIT || argument.contains(['\0', '\r', '\n']);
    if list.iter().any(bad) || (provider == "claude" && !claude_flags_valid(&list)) {
        return Err(Failure::refused(REFUSED, texts::INSTANCE_ARGUMENTS_INVALID));
    }
    Ok(list)
}

/// `providerInstanceControl`.
pub struct ProviderInstances {
    store: Arc<Store>,
    changes: tokio::sync::Mutex<()>,
    revisions: Mutex<HashMap<String, u64>>,
}

impl ProviderInstances {
    pub fn new(folder: &std::path::Path) -> Self {
        Self {
            store: Arc::new(Store::new(&INSTANCES, folder)),
            changes: tokio::sync::Mutex::new(()),
            revisions: Mutex::default(),
        }
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// `stored(provider, accountId)` (blocking).
    fn stored(store: &Store, provider: &str, account_id: &str) -> Outcome<Option<Instance>> {
        let kept = store.get()?;
        Ok(kept.get("instances").and_then(|instances| instances.get(instance_key(provider, account_id))).and_then(Instance::decode))
    }

    /// `setup(provider, accountId)` (blocking).
    fn setup(store: &Store, provider: &str, account_id: &str, secrets: &Arc<dyn ProviderSecrets>) -> Outcome<Value> {
        let instance = Self::stored(store, provider, account_id)?;
        let variables = instance.as_ref().map(|instance| instance.variables.as_slice()).unwrap_or_default();
        let variables = shown(variables, |name| secret_of(secrets, &instance_secret(provider, account_id, name)));
        Ok(json!({
            "provider": provider,
            "accountId": account_id,
            "variables": variables,
            "cliPath": instance.as_ref().and_then(|instance| instance.cli_path.clone()),
            "launchArguments": instance.map(|instance| instance.launch_arguments).unwrap_or_default(),
        }))
    }

    /// `accounts().exists(provider, accountId)`: the agent status lists the account.
    async fn exists(services: &AppServices, provider: &str, account_id: &str) -> bool {
        let Ok(status) = services.agents().get_status().await else { return false };
        status.get("providers").and_then(Value::as_array).is_some_and(|rows| {
            rows.iter().any(|row| {
                row.get("id").and_then(Value::as_str) == Some(provider)
                    && row.get("accounts").and_then(Value::as_array).is_some_and(|accounts| {
                        accounts.iter().any(|account| account.get("id").and_then(Value::as_str) == Some(account_id))
                    })
            })
        })
    }

    fn account_not_found(provider: &str) -> Failure {
        Failure::refused("ProviderInstanceRefused", fill(texts::ACCOUNT_NOT_FOUND, &[("provider", provider_name(provider))]))
    }

    /// `get(ref)`.
    pub async fn get(&self, provider: &str, account_id: &str, secrets: &Arc<dyn ProviderSecrets>, services: &AppServices) -> Outcome<Value> {
        if !Self::exists(services, provider, account_id).await {
            return Err(Self::account_not_found(provider));
        }
        let (store, provider, account_id, secrets) =
            (Arc::clone(&self.store), provider.to_owned(), account_id.to_owned(), Arc::clone(secrets));
        blocking(move || Self::setup(&store, &provider, &account_id, &secrets)).await
    }

    /// `resolve(provider, accountId)`: the launch setup of the instance (`ProviderInstanceLaunch`), or `None` (blocking).
    pub fn resolve(&self, provider: &str, account_id: &str, secrets: &Arc<dyn ProviderSecrets>) -> Outcome<Option<Value>> {
        if !INSTANCE_PROVIDERS.contains(&provider) {
            return Ok(None);
        }
        let Some(instance) = Self::stored(&self.store, provider, account_id)? else { return Ok(None) };
        let variables = resolved(&instance.variables, |name| secret_of(secrets, &instance_secret(provider, account_id, name)));
        let arguments = if ARGUMENT_PROVIDERS.contains(&provider) { instance.launch_arguments } else { Vec::new() };
        let revision = self.revisions.lock().unwrap_or_else(PoisonError::into_inner).get(&instance_key(provider, account_id)).copied();
        Ok(Some(json!({
            "variables": variables,
            "cliPath": instance.cli_path,
            "launchArguments": arguments,
            "revision": revision.unwrap_or(0).to_string(),
        })))
    }

    /// `write(provider, accountId, instance)`: the key leaves the map and, with an instance, comes back at the end.
    fn write(store: &Store, key: String, instance: Option<Value>) -> Outcome<Value> {
        store.update(|current| {
            let mut instances = current.get("instances").and_then(Value::as_object).cloned().unwrap_or_default();
            instances.shift_remove(&key);
            if let Some(instance) = instance {
                instances.insert(key, instance);
            }
            json!({ "instances": instances })
        })
    }

    /// `set(update)`: one change at a time; a new instance first gets its account (`accounts().add`).
    pub async fn set(&self, update: InstanceUpdate, secrets: &Arc<dyn ProviderSecrets>, services: &AppServices) -> Outcome<Value> {
        const REFUSED: &str = "ProviderInstanceRefused";
        let _one_at_a_time = self.changes.lock().await;
        let provider = update.provider.clone();
        let previous = match &update.account_id {
            Some(account_id) => {
                let (store, provider, account_id) = (Arc::clone(&self.store), provider.clone(), account_id.clone());
                blocking(move || Self::stored(&store, &provider, &account_id)).await?.map(|instance| instance.variables).unwrap_or_default()
            }
            None => Vec::new(),
        };
        if let Some(account_id) = &update.account_id
            && !Self::exists(services, &provider, account_id).await
        {
            return Err(Self::account_not_found(&provider));
        }
        let next = {
            let (provider, account_id, secrets) = (provider.clone(), update.account_id.clone(), Arc::clone(secrets));
            let (variables, previous) = (update.variables.clone(), previous.clone());
            blocking(move || {
                checked_variables(REFUSED, &provider, &variables, &previous, |name| {
                    account_id.as_deref().and_then(|account_id| secret_of(&secrets, &instance_secret(&provider, account_id, name)))
                })
            })
            .await?
        };
        let cli_path = checked_cli_path(update.cli_path.as_deref())?;
        let launch_arguments = checked_arguments(&provider, &update.launch_arguments)?;
        let keep: Vec<&str> = next.iter().filter(|variable| variable.sensitive).map(|variable| variable.name.as_str()).collect();
        let gone: Vec<&str> = previous
            .iter()
            .filter(|variable| variable.sensitive && !keep.contains(&variable.name.as_str()))
            .map(|variable| variable.name.as_str())
            .collect();
        if let Some(account_id) = &update.account_id {
            let removed: Vec<(String, Option<String>)> =
                gone.iter().map(|name| (instance_secret(&provider, account_id, name), None)).collect();
            deletable(secrets, &removed)?;
        }
        let account_id = match &update.account_id {
            Some(account_id) => account_id.clone(),
            None => {
                let label = update.label.clone().flatten();
                let added = services.agents().add_provider_instance(&provider, label.as_deref()).await;
                added.map_err(|error| Failure::wrapped("AgentLifecycleFailed", error.into()))?
            }
        };
        let written: Vec<(String, Option<String>)> = next
            .iter()
            .filter(|variable| variable.sensitive && variable.value.is_some())
            .map(|variable| (instance_secret(&provider, &account_id, &variable.name), variable.value.clone()))
            .collect();
        set_secrets(secrets, REFUSED, written).await?;
        let instance = Instance { variables: next.iter().map(Checked::stored).collect(), cli_path, launch_arguments };
        let empty = instance.variables.is_empty() && instance.cli_path.is_none() && instance.launch_arguments.is_empty();
        {
            let (store, key) = (Arc::clone(&self.store), instance_key(&provider, &account_id));
            let file = (!empty).then(|| instance.file());
            blocking(move || Self::write(&store, key, file).map_err(|failure| Failure::wrapped("PreferenceFileFailure", failure)))
                .await?;
        }
        let removed: Vec<(String, Option<String>)> =
            gone.iter().map(|name| (instance_secret(&provider, &account_id, name), None)).collect();
        set_secrets(secrets, REFUSED, removed).await?;
        *self.revisions.lock().unwrap_or_else(PoisonError::into_inner).entry(instance_key(&provider, &account_id)).or_insert(0) += 1;
        let agents = services.agents();
        agents.provider_instance_changed(&provider, &account_id).await;
        agents.notify_provider_settings_changed().await;
        let (store, secrets) = (Arc::clone(&self.store), Arc::clone(secrets));
        blocking(move || Self::setup(&store, &provider, &account_id, &secrets)).await
    }

    /// `remove(provider, accountId)`: the instance of a removed account and its sensitive values are deleted; a
    /// failure is ignored.
    pub async fn remove(&self, provider: &str, account_id: &str, secrets: &Arc<dyn ProviderSecrets>) {
        if !INSTANCE_PROVIDERS.contains(&provider) {
            return;
        }
        let (store, owned_provider, owned_account) = (Arc::clone(&self.store), provider.to_owned(), account_id.to_owned());
        let Ok(Some(instance)) = blocking(move || Self::stored(&store, &owned_provider, &owned_account)).await else { return };
        if !secrets.installed() && instance.variables.iter().any(|variable| variable.sensitive) {
            return;
        }
        let _one_at_a_time = self.changes.lock().await;
        let key = instance_key(provider, account_id);
        let store = Arc::clone(&self.store);
        let written = { let key = key.clone(); blocking(move || Self::write(&store, key, None)).await };
        if written.is_err() {
            return;
        }
        let secret_names: Vec<(String, Option<String>)> = instance
            .variables
            .iter()
            .filter(|variable| variable.sensitive)
            .map(|variable| (instance_secret(provider, account_id, &variable.name), None))
            .collect();
        if !secret_names.is_empty() && set_secrets(secrets, "ProviderInstanceRefused", secret_names).await.is_err() {
            return;
        }
        self.revisions.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
    }
}

impl HostAdmin {
    /// `getProviderEnvironment`, `setProviderEnvironment`, `getProviderInstance` and `setProviderInstance`.
    pub(crate) async fn provider_settings(
        &self,
        channel: &str,
        local: bool,
        servers: &dyn RemoteServers,
        server_id: &str,
        payload: Option<&Value>,
    ) -> Outcome<Value> {
        let payload = payload.unwrap_or(&Value::Null);
        let secrets = self.secrets();
        let services = self.services();
        match channel {
            "host-admin:get-provider-environment" => {
                let provider = parse_environment_provider(payload)?;
                if local {
                    let environment = Arc::clone(&self.provider_environment);
                    return blocking(move || environment.get(&provider, &secrets)).await;
                }
                let settings = route::PROVIDER_ENVIRONMENT_SETTINGS;
                let unsupported = texts::PROVIDER_ENVIRONMENT_UNSUPPORTED;
                remote::admin(servers, server_id, cap::PROVIDER_ENVIRONMENT, unsupported, settings, json!({ "provider": provider }), decode_environment)
                    .await
            }
            "host-admin:set-provider-environment" => {
                let update = parse_environment_update(payload)?;
                if local {
                    return self.provider_environment.set(update, &secrets, services).await;
                }
                let unsupported = texts::PROVIDER_ENVIRONMENT_UNSUPPORTED;
                let update_route = route::PROVIDER_ENVIRONMENT_UPDATE;
                remote::admin(servers, server_id, cap::PROVIDER_ENVIRONMENT, unsupported, update_route, update.wire(), decode_environment).await
            }
            "host-admin:get-provider-instance" => {
                let (provider, account_id) = parse_instance_ref(payload)?;
                if local {
                    return self.provider_instances.get(&provider, &account_id, &secrets, services).await;
                }
                let body = json!({ "provider": provider, "accountId": account_id });
                let unsupported = texts::PROVIDER_INSTANCES_UNSUPPORTED;
                remote::admin(servers, server_id, cap::PROVIDER_INSTANCES, unsupported, route::PROVIDER_INSTANCE_SETTINGS, body, decode_instance)
                    .await
            }
            _ => {
                let update = parse_instance_update(payload)?;
                if local {
                    return self.provider_instances.set(update, &secrets, services).await;
                }
                let unsupported = texts::PROVIDER_INSTANCES_UNSUPPORTED;
                let body = update.wire();
                remote::admin(servers, server_id, cap::PROVIDER_INSTANCES, unsupported, route::PROVIDER_INSTANCE_UPDATE, body, decode_instance)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_problems() {
        let names = vec!["A".to_owned(), "A".to_owned(), "PATH".to_owned()];
        assert_eq!(problem("claude", "A", &names), Some(texts::ENV_NAME_DUPLICATE));
        assert_eq!(problem("claude", "PATH", &names), Some(texts::ENV_NAME_RESERVED));
        assert_eq!(problem("grok", "GROK_HOME", &names), Some(texts::ENV_NAME_RESERVED));
        assert_eq!(problem("codex", "1A", &names), Some(texts::ENV_NAME_INVALID));
        assert_eq!(problem("codex", "_ok", &names), None);
        assert!(is_account_id(&json!("default")));
        assert!(is_account_id(&json!("a0123456789abcdef")));
        assert!(!is_account_id(&json!("a0123456789ABCDEF")));
    }

    #[test]
    fn claude_flags() {
        let list = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect::<Vec<_>>();
        assert!(claude_flags_valid(&list(&["--a", "b", "--c=d", "--e"])));
        assert!(!claude_flags_valid(&list(&["--a", "-b"])));
        assert!(!claude_flags_valid(&list(&["--"])));
        assert!(!claude_flags_valid(&list(&["x"])));
        assert_eq!(checked_arguments("grok", &list(&["--a"])).unwrap_err().message, "Grok does not take launch arguments.");
        assert_eq!(checked_arguments("grok", &list(&["  "])).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn files_decode_as_typescript_does() {
        let parsed = json!({
            "version": 1,
            "providers": {
                "claude": [{ "name": "A", "sensitive": false, "value": "1" }, { "name": "B", "sensitive": true, "value": "x" }, { "name": "1", "sensitive": false, "value": "" }],
                "grok": [],
                "codex": "no",
            },
        });
        assert_eq!(
            (ENVIRONMENT.decode)(&parsed).unwrap().to_string(),
            r#"{"providers":{"claude":[{"name":"A","sensitive":false,"value":"1"},{"name":"B","sensitive":true}]}}"#
        );
        let parsed = json!({
            "version": 1,
            "instances": {
                "claude:default": { "variables": [], "cliPath": null, "launchArguments": ["--a", 3] },
                "claude:other": { "variables": [], "cliPath": null, "launchArguments": [] },
                "grok:default": { "variables": [], "cliPath": 1, "launchArguments": [] },
            },
        });
        assert_eq!(
            (INSTANCES.decode)(&parsed).unwrap().to_string(),
            r#"{"instances":{"claude:default":{"variables":[],"cliPath":null,"launchArguments":["--a"]}}}"#
        );
    }

    #[test]
    fn payloads() {
        assert_eq!(parse_environment_update(&json!({ "provider": "grok", "variables": [] })).unwrap_err().message, "A provider with variables is required.");
        assert_eq!(parse_environment_update(&json!({ "provider": "grok" })).unwrap_err().message, "Invalid provider variables.");
        let update = parse_instance_update(&json!({
            "provider": "codex", "accountId": null, "label": "Work", "variables": [{ "name": "A", "value": null, "sensitive": true }],
            "cliPath": null, "launchArguments": [],
        }))
        .unwrap();
        assert_eq!(
            update.wire().to_string(),
            r#"{"provider":"codex","accountId":null,"label":"Work","variables":[{"name":"A","value":null,"sensitive":true}],"cliPath":null,"launchArguments":[]}"#
        );
        assert!(parse_instance_update(&json!({ "provider": "codex", "accountId": null, "label": 1, "variables": [], "cliPath": null, "launchArguments": [] })).is_err());
    }
}
