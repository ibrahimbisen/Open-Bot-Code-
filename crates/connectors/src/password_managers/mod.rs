pub mod pipe;
pub mod proton;
pub mod remote;

use crate::Connectors;
use crate::error::ConnError;
use crate::events::Events;
use crate::ipc::{on, on_routed, string_payload};
use crate::record_store::RecordStore;
use codebot_bridge::server::Registry;
use proton::{ProtonOptions, ProtonPass, ProtonRunner, SystemRunner};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub const CHANGED: &str = "password-managers:changed";
pub const MANAGER_IDS: [&str; 3] = ["onepassword", "bitwarden", "protonpass"];
pub const KEY_LIMIT: usize = 4_096;
pub const PASSWORD_LIMIT: usize = 1_024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectMethod {
    Browser,
    Key(String),
    ExtraPassword(String),
}

impl ConnectInput {
    /// The decoded input as `decodeConnectInput` gives it (the body of a remote `connect`).
    pub fn to_value(&self) -> Value {
        let method = match &self.method {
            ConnectMethod::Browser => serde_json::json!({ "kind": "browser" }),
            ConnectMethod::Key(key) => serde_json::json!({ "kind": "key", "key": key }),
            ConnectMethod::ExtraPassword(password) => serde_json::json!({ "kind": "extra-password", "password": password }),
        };
        serde_json::json!({ "manager": self.manager, "method": method })
    }
}

impl ConnectMethod {
    fn kind(&self) -> &'static str {
        match self {
            Self::Browser | Self::ExtraPassword(_) => "browser",
            Self::Key(_) => "key",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectInput {
    pub manager: String,
    pub method: ConnectMethod,
}

pub fn decode_manager(value: &Value) -> Result<String, ConnError> {
    match value.as_str() {
        Some(id) if MANAGER_IDS.contains(&id) => Ok(id.to_owned()),
        _ => Err(ConnError::new("Invalid password manager.")),
    }
}

pub fn decode_method(value: &Value) -> Result<ConnectMethod, ConnError> {
    let invalid = || ConnError::new("Invalid password manager connect method.");
    let Some(method) = value.as_object() else {
        return Err(invalid());
    };
    let field = |name: &str| method.get(name).cloned().unwrap_or(Value::Null);
    match method.get("kind").and_then(Value::as_str) {
        Some("browser") => Ok(ConnectMethod::Browser),
        Some("key") => {
            let key = string_payload(&field("key"), "key", KEY_LIMIT)?;
            crate::redact::register_secret(&key);
            Ok(ConnectMethod::Key(key))
        }
        Some("extra-password") => {
            let password = string_payload(&field("password"), "password", PASSWORD_LIMIT)?;
            crate::redact::register_short_secret(&password);
            Ok(ConnectMethod::ExtraPassword(password))
        }
        _ => Err(invalid()),
    }
}

pub fn decode_connect_input(value: &Value) -> Result<ConnectInput, ConnError> {
    let Some(input) = value.as_object() else {
        return Err(ConnError::new("Invalid password manager connect input."));
    };
    let manager = decode_manager(input.get("manager").unwrap_or(&Value::Null))?;
    let method = decode_method(input.get("method").unwrap_or(&Value::Null))?;
    Ok(ConnectInput { manager, method })
}

pub struct PasswordManagerParts {
    pub runner: Arc<dyn ProtonRunner>,
    pub installer: Option<proton::Installer>,
    pub host_name: String,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
}

pub fn host_name() -> String {
    #[cfg(unix)]
    {
        nix::unistd::gethostname().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
}

impl PasswordManagerParts {
    pub fn system(user_data: &Path) -> Self {
        let installer = crate::bitwarden::runtime_target()
            .and_then(|target| proton::system_installer(user_data.join("provider-state").join("protonpass-cli"), target));
        Self { runner: Arc::new(SystemRunner), installer, host_name: host_name(), now: Arc::new(|| crate::serde_js::now_ms() as f64) }
    }
}

pub struct PasswordManagers {
    proton: Arc<ProtonPass>,
}

impl PasswordManagers {
    pub fn new(user_data: &Path, cipher: Arc<dyn crate::cipher::SecretCipher>, parts: PasswordManagerParts, events: &Arc<Events>) -> Self {
        let store = RecordStore::new(user_data.join(crate::PROTONPASS_CONNECTOR_FILE), cipher, crate::text::text("error.connector.protonPassFileUnreadable"));
        let proton = ProtonPass::new(ProtonOptions {
            store,
            data_directory: user_data.join("provider-state").join("protonpass-host"),
            host_name: parts.host_name,
            installer: parts.installer,
            runner: parts.runner,
            now: parts.now,
        });
        let sink = Arc::clone(events);
        proton.set_emitter(Arc::new(move |status: Value| sink.send(CHANGED, status)));
        Self { proton }
    }

    pub fn proton(&self) -> &Arc<ProtonPass> {
        &self.proton
    }

    pub async fn load(&self) {
        self.proton.load().await;
    }

    pub async fn dispose(&self) {
        self.proton.dispose().await;
    }

    pub fn list(&self) -> Value {
        Value::Array(vec![self.proton.status()])
    }

    pub fn refusal(&self, manager: &str, method: Option<&ConnectMethod>) -> Option<String> {
        if manager != "protonpass" {
            return Some(crate::text::text("error.connector.passwordManagerUnknown"));
        }
        let method = method?;
        let status = self.proton.status();
        let allowed = status.get("methods").and_then(Value::as_array).is_some_and(|methods| methods.iter().any(|known| known == method.kind()));
        (!allowed).then(|| crate::text::text("error.connector.passwordManagerMethod"))
    }

    pub async fn connect(&self, input: ConnectInput) -> Result<Value, ConnError> {
        if let Some(refused) = self.refusal(&input.manager, Some(&input.method)) {
            return Err(ConnError::new(refused));
        }
        match input.method {
            ConnectMethod::Browser => self.proton.connect_browser().await,
            ConnectMethod::Key(key) => self.proton.connect_key(&key).await,
            ConnectMethod::ExtraPassword(password) => self.proton.connect_extra_password(password).await,
        }
    }

    pub async fn cancel(&self, manager: &str) -> Result<Value, ConnError> {
        if let Some(refused) = self.refusal(manager, None) {
            return Err(ConnError::new(refused));
        }
        Ok(self.proton.cancel().await)
    }

    pub async fn disconnect(&self, manager: &str) -> Result<Value, ConnError> {
        if let Some(refused) = self.refusal(manager, None) {
            return Err(ConnError::new(refused));
        }
        self.proton.disconnect().await
    }

    pub fn sign_in_page(&self, manager: &str) -> Option<String> {
        if manager != "protonpass" {
            return None;
        }
        let url = self.proton.sign_in_url();
        codebot_catalog::password::allowed_sign_in_page(url.as_deref(), proton::SIGN_IN_HOSTS)
    }

    /// `signInPage(manager, status)`: the sign-in page of a status that another server gave.
    pub fn sign_in_page_of(&self, manager: &str, status: &Value) -> Option<String> {
        if manager != "protonpass" {
            return None;
        }
        codebot_catalog::password::allowed_sign_in_page(status.get("signInUrl").and_then(Value::as_str), proton::SIGN_IN_HOSTS)
    }
}

async fn open_sign_in(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let manager = decode_manager(&payload)?;
    let Some(page) = connectors.password_managers().sign_in_page(&manager) else {
        return Err(ConnError::text("error.connector.passwordManagerNoSignIn"));
    };
    connectors.effects().open_link(page).await?;
    Ok(Value::Null)
}

async fn connect(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let input = decode_connect_input(&payload)?;
    connectors.password_managers().connect(input).await
}

async fn cancel(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let manager = decode_manager(&payload)?;
    connectors.password_managers().cancel(&manager).await
}

async fn disconnect(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let manager = decode_manager(&payload)?;
    connectors.password_managers().disconnect(&manager).await
}

pub fn register(registry: &mut Registry, connectors: &Arc<Connectors>) {
    on(registry, connectors, "password-managers:list", |connectors, _| async move { Ok(connectors.password_managers().list()) });
    on(registry, connectors, "password-managers:connect", connect);
    on(registry, connectors, "password-managers:cancel", cancel);
    on(registry, connectors, "password-managers:disconnect", disconnect);
    on(registry, connectors, "password-managers:open-sign-in", open_sign_in);
    on_routed(
        registry,
        connectors,
        "password-managers:host-list",
        |connectors, _| async move { Ok(connectors.password_managers().list()) },
        |connectors, server, _| async move { remote::list(&connectors, &server).await },
    );
    on_routed(registry, connectors, "password-managers:host-connect", connect, |connectors, server, payload| async move {
        let input = decode_connect_input(&payload)?;
        remote::post_status(&connectors, &server, remote::CONNECT_ROUTE, input.to_value()).await
    });
    on_routed(registry, connectors, "password-managers:host-cancel", cancel, |connectors, server, payload| async move {
        let manager = decode_manager(&payload)?;
        remote::post_status(&connectors, &server, remote::CANCEL_ROUTE, serde_json::json!({ "manager": manager })).await
    });
    on_routed(registry, connectors, "password-managers:host-disconnect", disconnect, |connectors, server, payload| async move {
        let manager = decode_manager(&payload)?;
        remote::post_status(&connectors, &server, remote::DISCONNECT_ROUTE, serde_json::json!({ "manager": manager })).await
    });
    on_routed(registry, connectors, "password-managers:host-open-sign-in", open_sign_in, remote::open_sign_in);
}
