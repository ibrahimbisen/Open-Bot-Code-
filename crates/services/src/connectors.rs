//! Connector config parsing and the encrypted record stores (`github-connector-config.ts`, `github-connector-store.ts`,
//! `onepassword-connector-store.ts`, `bitwarden-connector-store.ts`). OAuth and network flows stay in TypeScript.
//! The record is sealed with a `Cipher` and wrapped as `{"version":1,"record":"<base64>"}`.
use crate::{Cipher, NOT_RUN, ServiceError, fsutil::write_atomically, js_len};
use base64::Engine;
use codebot_os::safe_storage::crypto::node_base64_decode;
use regex::Regex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::LazyLock;

const GITHUB_APP_CLIENT_ID: &str = "Iv23lik5pzHz70cb0RUL";
const GITHUB_APP_SLUG: &str = "codebotgit";
const MAX_ENVELOPE_CHARS: usize = 64 * 1024;

static CLIENT_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9.]+$").expect("regex"));
static SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9-]+$").expect("regex"));

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubAppConfig {
    pub client_id: String,
    pub slug: String,
}

/// `githubAppConfig(env)`: the environment may override the client id and slug; bad values give None.
pub fn github_app_config(env: &BTreeMap<String, String>) -> Option<GitHubAppConfig> {
    let pick = |name: &str, default: &str| {
        let value = env.get(name).map_or("", |v| codebot_catalog::skills::js_trim(v));
        if value.is_empty() { default.to_owned() } else { value.to_owned() }
    };
    let client_id = pick("CODEBOT_GITHUB_CLIENT_ID", GITHUB_APP_CLIENT_ID);
    let slug = pick("CODEBOT_GITHUB_APP_SLUG", GITHUB_APP_SLUG);
    (CLIENT_ID.is_match(&client_id) && SLUG.is_match(&slug)).then_some(GitHubAppConfig { client_id, slug })
}

/// The three record kinds, with the English error text the TypeScript stores use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConnectorKind {
    GitHub,
    OnePassword,
    Bitwarden,
}

impl ConnectorKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "github" => Some(Self::GitHub),
            "onepassword" => Some(Self::OnePassword),
            "bitwarden" => Some(Self::Bitwarden),
            _ => None,
        }
    }
    fn unreadable(self) -> &'static str {
        match self {
            Self::GitHub => "The GitHub connection file is unreadable.",
            Self::OnePassword => "The 1Password connection file is unreadable.",
            Self::Bitwarden => "The Bitwarden connection file is unreadable.",
        }
    }
    fn too_large(self) -> &'static str {
        match self {
            Self::GitHub => "The GitHub connection file is too large.",
            Self::OnePassword => "The 1Password connection file is too large.",
            Self::Bitwarden => self.unreadable(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpProxy {
    /// A JS number (`8080.0` and `8.08e3` are 8080 too); `valid` checks `int().min(1).max(65_535)`.
    pub port: f64,
    pub secret: String,
}

/// A field that must be present but may be `null` (zod `.nullable()`; serde would take a missing key as `None`).
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRecord {
    pub access_token: String,
    #[serde(deserialize_with = "present")]
    pub access_token_expires_at: Option<f64>,
    #[serde(deserialize_with = "present")]
    pub refresh_token: Option<String>,
    #[serde(deserialize_with = "present")]
    pub refresh_token_expires_at: Option<f64>,
    pub login: String,
    pub user_id: f64,
    #[serde(deserialize_with = "present")]
    pub avatar_url: Option<String>,
    /// `None`: the key is absent. `Some(None)`: the key is `null` (the TypeScript record keeps both shapes).
    #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
    pub mcp_proxy: Option<Option<McpProxy>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnePasswordRecord {
    pub token: String,
    #[serde(deserialize_with = "present")]
    pub account_id: Option<String>,
    pub connected_at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BitwardenRecord {
    pub server_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub master_password: String,
    pub connected_at: f64,
}

fn double_option<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Option<McpProxy>>, D::Error> {
    Option::<McpProxy>::deserialize(deserializer).map(Some)
}

/// A record that knows its extra rules (the zod `min(1)` and range checks).
pub trait ConnectorRecord: Serialize + DeserializeOwned + Clone {
    const KIND: ConnectorKind;
    fn valid(&self) -> bool;
}

impl ConnectorRecord for GitHubRecord {
    const KIND: ConnectorKind = ConnectorKind::GitHub;
    fn valid(&self) -> bool {
        !self.access_token.is_empty()
            && self.refresh_token.as_ref().is_none_or(|t| !t.is_empty())
            && !self.login.is_empty()
            && self.mcp_proxy.as_ref().and_then(Option::as_ref).is_none_or(|p| p.port.fract() == 0.0 && (1.0..=65_535.0).contains(&p.port) && js_len(&p.secret) >= 32)
    }
}
impl ConnectorRecord for OnePasswordRecord {
    const KIND: ConnectorKind = ConnectorKind::OnePassword;
    fn valid(&self) -> bool {
        !self.token.is_empty() && self.account_id.as_ref().is_none_or(|a| !a.is_empty())
    }
}
impl ConnectorRecord for BitwardenRecord {
    const KIND: ConnectorKind = ConnectorKind::Bitwarden;
    fn valid(&self) -> bool {
        true
    }
}

enum ReadFailure {
    Message(String),
    NotRun(ServiceError),
}

/// The encrypted single-record file store.
pub struct ConnectorStore<R: ConnectorRecord> {
    path: PathBuf,
    cipher: Box<dyn Cipher>,
    record: Option<R>,
}

impl<R: ConnectorRecord> ConnectorStore<R> {
    pub fn new(path: impl Into<PathBuf>, cipher: Box<dyn Cipher>) -> Self {
        Self { path: path.into(), cipher, record: None }
    }

    /// `load()`: returns the error the TypeScript store returns (None on success); the record is None after a failure.
    pub fn load(&mut self) -> Option<String> {
        self.load_checked().unwrap_or_else(|error| Some(error.message))
    }

    /// `load()` for the app: like [`Self::load`], but a cipher that did not run (`NOT_RUN`) is an `Err`, so that the
    /// app reads the file itself instead of taking it as unreadable.
    pub fn load_checked(&mut self) -> Result<Option<String>, ServiceError> {
        self.record = None;
        match self.read() {
            Ok(record) => {
                self.record = record;
                Ok(None)
            }
            Err(ReadFailure::Message(message)) => Ok(Some(message)),
            Err(ReadFailure::NotRun(error)) => Err(error),
        }
    }

    fn read(&self) -> Result<Option<R>, ReadFailure> {
        // `readFile(path, "utf8")`: bad UTF-8 becomes U+FFFD.
        let source = match std::fs::read(&self.path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(ReadFailure::Message(e.to_string())),
        };
        if js_len(&source) > MAX_ENVELOPE_CHARS {
            return Err(ReadFailure::Message(R::KIND.too_large().to_owned()));
        }
        let unreadable = || ReadFailure::Message(R::KIND.unreadable().to_owned());
        let envelope: Value = serde_json::from_str(&source).map_err(|_| unreadable())?;
        // `literal(1)` after `JSON.parse`: `1.0` is 1 too.
        if envelope.get("version").and_then(Value::as_f64) != Some(1.0) {
            return Err(unreadable());
        }
        let sealed = envelope.get("record").and_then(Value::as_str).ok_or_else(unreadable)?;
        // `Buffer.from(record, "base64")` is lenient.
        let plain = match self.cipher.decrypt(&node_base64_decode(sealed)) {
            Ok(plain) => plain,
            Err(error) if error.code == NOT_RUN => return Err(ReadFailure::NotRun(error)),
            Err(_) => return Err(unreadable()),
        };
        // Through a `Value` first: a repeated key keeps its last value, like `JSON.parse`.
        let record: R = serde_json::from_str::<Value>(&plain).and_then(serde_json::from_value).map_err(|_| unreadable())?;
        record.valid().then_some(Some(record)).ok_or_else(unreadable)
    }

    /// The `write` of the app: `plain` is `JSON.stringify(record)` of the record the app passed (written as given,
    /// like the TypeScript store, which does not check it).
    pub fn write_plain(&mut self, plain: &str) -> Result<(), ServiceError> {
        let sealed = base64::engine::general_purpose::STANDARD.encode(self.cipher.encrypt(plain)?);
        write_atomically(&self.path, &format!("{{\"version\":1,\"record\":\"{sealed}\"}}\n"), true)?;
        Ok(())
    }

    pub fn read_record(&self) -> Option<&R> {
        self.record.as_ref()
    }

    /// `write(record, current)`: false (and nothing kept) when `current()` turns false before or after the write.
    pub fn write(&mut self, record: R, current: impl Fn() -> bool) -> Result<bool, ServiceError> {
        if !current() {
            return Ok(false);
        }
        self.write_file(&record)?;
        if !current() {
            self.remove_file()?;
            self.record = None;
            return Ok(false);
        }
        self.record = Some(record);
        Ok(true)
    }

    /// The sealed file of `record` (`JSON.stringify(record)`), without changing the record in memory.
    pub fn write_file(&self, record: &R) -> Result<(), ServiceError> {
        let value = crate::js::js_numbers(serde_json::to_value(record).map_err(|e| ServiceError::failed(e.to_string()))?);
        let sealed = base64::engine::general_purpose::STANDARD.encode(self.cipher.encrypt(&crate::js::stringify(&value))?);
        write_atomically(&self.path, &format!("{{\"version\":1,\"record\":\"{sealed}\"}}\n"), true)?;
        Ok(())
    }

    /// `rm(path, { force: true })`.
    pub fn remove_file(&self) -> Result<(), ServiceError> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn set_record(&mut self, record: Option<R>) {
        self.record = record;
    }

    /// The cipher for the next reads and writes (the app's storage state can change between calls).
    pub fn set_cipher(&mut self, cipher: Box<dyn Cipher>) {
        self.cipher = cipher;
    }

    pub fn clear(&mut self) -> Result<(), ServiceError> {
        self.record = None;
        self.remove_file()
    }
}
