use crate::Connectors;
use crate::error::ConnError;
use crate::events::Events;
use crate::ipc::{on, on_routed, string_payload};
use codebot_bridge::server::Registry;
use codebot_services::bitwarden::BwError;
use codebot_services::bw_cli::{CliInstaller, ManagedCli};
use codebot_services::bw_host::{BwHost, Emitter, HostParts, Snapshot};
use codebot_services::secret_cipher::AppCipher;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub const CHANGED: &str = "bitwarden-connector:changed";
pub const URL_LIMIT: usize = 2_048;
pub const KEY_LIMIT: usize = 256;
pub const PASSWORD_LIMIT: usize = 1_024;
pub const SESSION_KEY_LIMIT: usize = 4096;
pub const CAPABILITY: &str = "bitwarden-connector-v1";
pub const STATUS_ROUTE: &str = "/v1/admin/connectors/bitwarden/status";
pub const CONNECT_ROUTE: &str = "/v1/admin/connectors/bitwarden/connect";
pub const DISCONNECT_ROUTE: &str = "/v1/admin/connectors/bitwarden/disconnect";

pub struct Bitwarden {
    host: Arc<BwHost>,
    events: Arc<Events>,
}

pub fn runtime_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("windows", "x86_64") => Some("win32-x64"),
        _ => None,
    }
}

pub struct HostInput {
    pub server_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub master_password: String,
}

fn require(value: Option<&Value>, field: &str, limit: usize) -> Result<String, ConnError> {
    string_payload(value.unwrap_or(&Value::Null), field, limit)
}

pub fn decode_host_connect_input(value: &Value) -> Result<HostInput, ConnError> {
    let object = value.as_object().ok_or_else(|| ConnError::new("Invalid Bitwarden connect input."))?;
    let trimmed = |text: String| codebot_catalog::skills::js_trim(&text).to_owned();
    let input = HostInput {
        server_url: trimmed(require(object.get("serverUrl"), "serverUrl", URL_LIMIT)?),
        client_id: trimmed(require(object.get("clientId"), "clientId", KEY_LIMIT)?),
        client_secret: trimmed(require(object.get("clientSecret"), "clientSecret", KEY_LIMIT)?),
        master_password: require(object.get("masterPassword"), "masterPassword", PASSWORD_LIMIT)?,
    };
    crate::redact::register_secret(&input.client_id);
    crate::redact::register_secret(&input.client_secret);
    crate::redact::register_short_secret(&input.master_password);
    Ok(input)
}

impl HostInput {
    /// The decoded input as `decodeHostConnectInput` gives it (the body of a remote `connect`).
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "serverUrl": self.server_url,
            "clientId": self.client_id,
            "clientSecret": self.client_secret,
            "masterPassword": self.master_password,
        })
    }
}

/// `decodeHostBitwardenConnectorStatus(value)`.
pub fn decode_host_status(value: &Value) -> Result<Value, String> {
    let invalid = || "Invalid Bitwarden connector response.".to_owned();
    let status = value.as_object().ok_or_else(invalid)?;
    let state = status.get("state").and_then(Value::as_str).ok_or_else(invalid)?;
    if !crate::remote::is_nullable_string(status.get("serverUrl")) || !crate::remote::is_nullable_string(status.get("error")) {
        return Err(invalid());
    }
    Ok(serde_json::json!({
        "connected": state == "connected",
        "connecting": state == "connecting",
        "serverUrl": status["serverUrl"],
        "error": status["error"],
    }))
}

async fn remote_post(connectors: &Connectors, server: &str, path: &'static str, body: Value) -> Result<Value, ConnError> {
    crate::remote::post(connectors, server, CAPABILITY, path, body, decode_host_status).await
}

fn status_value(snapshot: &Snapshot) -> Value {
    serde_json::to_value(&snapshot.status).unwrap_or(Value::Null)
}

fn failure(error: BwError) -> ConnError {
    ConnError::new(error.text())
}

impl Bitwarden {
    pub fn new(user_data: &Path, cipher: AppCipher, parts: Option<HostParts>, events: Arc<Events>) -> Self {
        let mut parts = parts.unwrap_or_else(HostParts::system);
        if parts.installer.is_none() {
            parts.installer = runtime_target()
                .and_then(|target| ManagedCli::for_target(user_data.join("provider-state").join("bitwarden-cli"), target))
                .map(|cli| Arc::new(cli) as Arc<dyn CliInstaller>);
        }
        let host = BwHost::new(
            parts,
            user_data.join(crate::BITWARDEN_CONNECTOR_FILE),
            user_data.join("provider-state").join("bitwarden-host"),
            cipher,
        );
        let sink = Arc::clone(&events);
        let emitter: Emitter = Arc::new(move |name: &str, payload: Value| forward(&sink, name, &payload));
        host.set_emitter(emitter);
        // The host registers its saved record, unlock key and secrets in the app's redaction (RP-017).
        host.set_secret_sink(Arc::new(|value: &str, allow_short: bool| {
            if allow_short { crate::redact::register_short_secret(value) } else { crate::redact::register_secret(value) }
        }));
        Self { host, events }
    }

    pub fn load(&self) {
        if let Err(error) = self.host.load() {
            tracing::warn!(target: "bitwarden-connector", error = %error.message, "The Bitwarden connection file could not be read.");
        }
    }

    async fn run<F>(self: &Arc<Self>, work: F) -> Result<Value, ConnError>
    where
        F: FnOnce(&BwHost) -> Result<Snapshot, BwError> + Send + 'static,
    {
        let service = Arc::clone(self);
        let outcome = tokio::task::spawn_blocking(move || work(&service.host)).await;
        self.events.flush().await;
        outcome.map_err(|error| ConnError::new(error.to_string()))?.map(|snapshot| status_value(&snapshot)).map_err(failure)
    }

    pub fn status(&self) -> Value {
        status_value(&self.host.snapshot())
    }

    pub fn connected(&self) -> bool {
        self.host.connected()
    }

    pub async fn connect(self: &Arc<Self>, key: String) -> Result<Value, ConnError> {
        crate::redact::register_secret(&key);
        self.run(move |host| host.connect(&key)).await
    }

    pub async fn connect_with_api_key(self: &Arc<Self>, input: HostInput) -> Result<Value, ConnError> {
        let service = Arc::clone(self);
        let outcome = tokio::task::spawn_blocking(move || {
            service.host.connect_with_api_key(&input.server_url, &input.client_id, &input.client_secret, &input.master_password)
        })
        .await;
        self.events.flush().await;
        outcome.map_err(|error| ConnError::new(error.to_string()))?.map(|snapshot| status_value(&snapshot)).map_err(failure)
    }

    pub async fn disconnect(self: &Arc<Self>) -> Result<Value, ConnError> {
        self.run(|host| host.disconnect()).await
    }

    pub fn dispose(&self) {
        self.host.dispose();
    }

    pub fn host(&self) -> &Arc<BwHost> {
        &self.host
    }
}

fn forward(events: &Events, name: &str, payload: &Value) {
    match name {
        "changed" => events.send(CHANGED, payload.get("status").cloned().unwrap_or(Value::Null)),
        "log" => {
            let message = payload.get("message").and_then(Value::as_str).unwrap_or_default();
            let cause = payload.get("cause").and_then(Value::as_str).unwrap_or_default();
            match payload.get("level").and_then(Value::as_str) {
                Some("error") => tracing::error!(target: "bitwarden-connector", cause, "{message}"),
                Some("info") => tracing::info!(target: "bitwarden-connector", cause, "{message}"),
                _ => tracing::warn!(target: "bitwarden-connector", cause, "{message}"),
            }
        }
        "keyFileMade" => {
            let reason = payload.get("reason").and_then(Value::as_str).unwrap_or_default();
            tracing::warn!(target: "bitwarden-connector", reason, "The app made a new secret storage key file.");
        }
        _ => {}
    }
}

pub fn register(registry: &mut Registry, connectors: &Arc<Connectors>) {
    on(registry, connectors, "bitwarden-connector:status", |connectors, _| async move { Ok(connectors.bitwarden().status()) });
    on(registry, connectors, "bitwarden-connector:connect", |connectors, payload| async move {
        let key = string_payload(&payload, "sessionKey", SESSION_KEY_LIMIT)?;
        connectors.bitwarden().connect(key).await
    });
    on(registry, connectors, "bitwarden-connector:disconnect", |connectors, _| async move { connectors.bitwarden().disconnect().await });
    on_routed(
        registry,
        connectors,
        "bitwarden-connector:host-status",
        |connectors, _| async move { Ok(connectors.bitwarden().status()) },
        |connectors, server, _| async move { remote_post(&connectors, &server, STATUS_ROUTE, serde_json::json!({})).await },
    );
    on_routed(
        registry,
        connectors,
        "bitwarden-connector:host-connect",
        |connectors, payload| async move {
            let input = decode_host_connect_input(&payload)?;
            connectors.bitwarden().connect_with_api_key(input).await
        },
        |connectors, server, payload| async move {
            let input = decode_host_connect_input(&payload)?;
            remote_post(&connectors, &server, CONNECT_ROUTE, input.to_value()).await
        },
    );
    on_routed(
        registry,
        connectors,
        "bitwarden-connector:host-disconnect",
        |connectors, _| async move { connectors.bitwarden().disconnect().await },
        |connectors, server, _| async move { remote_post(&connectors, &server, DISCONNECT_ROUTE, serde_json::json!({})).await },
    );
}
