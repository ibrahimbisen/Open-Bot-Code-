//! The OpenCode server setting (`src/main/opencode-server-store.ts`) and its check (`checkOpenCodeServer` of
//! `src/backend/opencode-remote-server.ts`), with the contract helpers of `packages/contracts/src/ipc-opencode-server.ts`
//! (`openCodeServerUrl`, `openCodeServerVersionSupported`, `OPENCODE_SERVER_LIMITS`). The preference file and the
//! password secret stay with the caller (the app's `providers` channel). Conformance: `tests/opencode_server.rs`
//! against `tests/fixtures/opencode-server.cases.json` (recorder `tests/ts/record-opencode-server.ts`).

use std::time::Duration;

use base64::Engine;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::OnceLock;
use url::Url;

pub const DEFAULT_USERNAME: &str = "opencode";
pub const MIN_VERSION: &str = "2.0.0";
pub const LIMIT_URL: usize = 2_048;
pub const LIMIT_USERNAME: usize = 256;
pub const LIMIT_PASSWORD: usize = 1_024;
pub const LIMIT_FOLDER: usize = 4_096;
/// `codebot:opencode-server-password`: the name of the password in the provider credential store.
pub const PASSWORD_SECRET: &str = "codebot:opencode-server-password";
/// `OPENCODE_SERVER_PREFERENCE_FILE`.
pub const PREFERENCE_FILE: &str = "codebot-opencode-server-v1.json";
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

pub mod text {
    pub const NO_ADDRESS: &str = "Enter the address of your OpenCode server in Settings > Providers > OpenCode, or choose to start OpenCode on this computer.";
    pub const INVALID_URL: &str = "This is not a valid server address. Use a form such as http://192.168.1.20:4096, with no password in it.";
    pub const FIELD_TOO_LONG: &str = "A value of the OpenCode server setting is too long.";
    pub const UPDATE_INVALID: &str = "The OpenCode server settings are not valid.";
    pub const CHECK_INVALID: &str = "The OpenCode server check is not valid.";
}

/// UTF-16 length, as JavaScript's `length`.
fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// JavaScript `String.prototype.trim` (white space and line ends of ECMAScript).
pub fn js_trim(text: &str) -> &str {
    let space = |c: char| {
        matches!(c, '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | '\u{20}' | '\u{a0}' | '\u{1680}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
            || ('\u{2000}'..='\u{200a}').contains(&c)
    };
    text.trim_matches(space)
}

pub fn is_mode(value: &Value) -> bool {
    matches!(value.as_str(), Some("local" | "remote"))
}

fn scheme_prefix() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").expect("scheme"))
}

/// `openCodeServerUrl(value)`: the origin and path of an `http:` or `https:` address without a user, query or hash,
/// without trailing slashes; `None` when it is not one.
pub fn server_url(value: &str) -> Option<String> {
    let trimmed = js_trim(value);
    if trimmed.is_empty() || js_len(trimmed) > LIMIT_URL {
        return None;
    }
    let candidate = if scheme_prefix().is_match(trimmed) { trimmed.to_string() } else { format!("http://{trimmed}") };
    let parsed = Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some_and(|q| !q.is_empty())
        || parsed.fragment().is_some_and(|f| !f.is_empty())
        || parsed.host_str().is_none_or(str::is_empty)
    {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    let path = parsed.path().trim_end_matches('/');
    Some(format!("{origin}{path}"))
}

/// `openCodeServerVersionSupported(version)`: the major version (after an optional `v`) is at least 2.
pub fn version_supported(version: &str) -> bool {
    let rest = version.strip_prefix(['v', 'V']).unwrap_or(version);
    // `Number.parseInt` reads optional white space, a sign, then digits.
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let (negative, digits) = match rest.as_bytes().first() {
        Some(b'-') => (true, &rest[1..]),
        Some(b'+') => (false, &rest[1..]),
        _ => (false, rest),
    };
    let digits: String = digits.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return false;
    }
    let major: f64 = digits.parse().unwrap_or(f64::INFINITY);
    let major = if negative { -major } else { major };
    major.is_finite() && major >= 2.0
}

/// The saved setting (`StoredOpenCodeServer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub mode: String,
    pub url: String,
    pub username: String,
    pub folder: String,
}

impl Default for Stored {
    fn default() -> Self {
        Self { mode: "local".into(), url: String::new(), username: String::new(), folder: String::new() }
    }
}

impl Stored {
    /// The preference store's `decode`: `None` for a file that is not version 1 or has no valid mode.
    pub fn decode(parsed: &Value) -> Option<Self> {
        let object = parsed.as_object()?;
        if object.get("version") != Some(&json!(1)) || !object.get("mode").is_some_and(is_mode) {
            return None;
        }
        let text = |key: &str| object.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        Some(Self { mode: text("mode"), url: text("url"), username: text("username"), folder: text("folder") })
    }

    /// What the preference file holds: `{ version: 1, ...value }`.
    pub fn file(&self) -> Value {
        json!({ "version": 1, "mode": self.mode, "url": self.url, "username": self.username, "folder": self.folder })
    }

    /// `get()`: the setting and whether a password is saved.
    pub fn settings(&self, password_saved: bool) -> Value {
        json!({ "mode": self.mode, "url": self.url, "username": self.username, "folder": self.folder, "passwordSaved": password_saved })
    }

    /// `resolve()`: the connection of a remote setting (`null` for a local one or one without an address), as JSON
    /// (the TS code compares `JSON.stringify(resolve())` before and after a change).
    pub fn connection(&self, password: Option<&str>) -> Value {
        if self.mode != "remote" || self.url.is_empty() {
            return Value::Null;
        }
        json!({
            "url": self.url,
            "username": if self.username.is_empty() { DEFAULT_USERNAME } else { &self.username },
            "password": password,
            "folder": if self.folder.is_empty() { Value::Null } else { json!(self.folder) },
        })
    }
}

/// `OpenCodeServerUpdate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub mode: String,
    pub url: String,
    pub username: String,
    pub folder: String,
    pub password: Option<String>,
    pub clear_password: bool,
}

/// `boundedString(value, field, maxLength)` of provider-handlers.ts.
fn bounded(value: Option<&Value>, field: &str, max: usize) -> Result<String, String> {
    let Some(text) = value.and_then(Value::as_str) else { return Err(format!("{field} must be text.")) };
    if js_len(text) > max {
        return Err(format!("{field} is too long."));
    }
    Ok(text.to_string())
}

/// `parseOpenCodeServerUpdate`. `Err` is the error text.
pub fn parse_update(value: &Value) -> Result<Update, String> {
    let Some(object) = value.as_object().filter(|o| o.get("mode").is_some_and(is_mode)) else {
        return Err(text::UPDATE_INVALID.into());
    };
    Ok(Update {
        mode: object["mode"].as_str().unwrap_or_default().to_string(),
        url: bounded(object.get("url"), "url", LIMIT_URL)?,
        username: bounded(object.get("username"), "username", LIMIT_USERNAME)?,
        folder: bounded(object.get("folder"), "folder", LIMIT_FOLDER)?,
        password: match object.get("password") {
            Some(Value::Null) => None,
            other => Some(bounded(other, "password", LIMIT_PASSWORD)?),
        },
        clear_password: object.get("clearPassword") == Some(&json!(true)),
    })
}

/// `OpenCodeServerCheckInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckInput {
    pub url: String,
    pub username: String,
    pub password: Option<String>,
}

/// `parseOpenCodeServerCheckInput`.
pub fn parse_check(value: &Value) -> Result<CheckInput, String> {
    let Some(object) = value.as_object() else { return Err(text::CHECK_INVALID.into()) };
    Ok(CheckInput {
        url: bounded(object.get("url"), "url", LIMIT_URL)?,
        username: bounded(object.get("username"), "username", LIMIT_USERNAME)?,
        password: match object.get("password") {
            None | Some(Value::Null) => None,
            other => Some(bounded(other, "password", LIMIT_PASSWORD)?),
        },
    })
}

/// `checkedUpdate(update)`: the setting to save, or the refusal text.
pub fn checked_update(update: &Update) -> Result<Stored, &'static str> {
    let username = js_trim(&update.username).to_string();
    let folder = js_trim(&update.folder).to_string();
    if js_len(&username) > LIMIT_USERNAME || js_len(&folder) > LIMIT_FOLDER {
        return Err(text::FIELD_TOO_LONG);
    }
    if update.password.as_deref().is_some_and(|p| js_len(p) > LIMIT_PASSWORD) {
        return Err(text::FIELD_TOO_LONG);
    }
    let url = if js_trim(&update.url).is_empty() { String::new() } else { server_url(&update.url).ok_or(text::INVALID_URL)? };
    if update.mode == "remote" && url.is_empty() {
        return Err(text::NO_ADDRESS);
    }
    Ok(Stored { mode: update.mode.clone(), url, username, folder })
}

/// The secret change of `set(update)`: `Some(None)` removes the password, `Some(Some(p))` saves it, `None` keeps it.
pub fn password_change(update: &Update) -> Option<Option<String>> {
    if update.clear_password {
        return Some(None);
    }
    match &update.password {
        Some(secret) if !secret.is_empty() => Some(Some(secret.clone())),
        _ => None,
    }
}

/// One HTTP answer of the server (`None` from [`ServerHttp::get`] when the request did not reach it).
#[derive(Debug, Clone, PartialEq)]
pub struct ServerReply {
    pub status: u16,
    pub text: String,
}

/// A GET to the OpenCode server (`fetch` with `redirect: "error"` and a time limit). Tests pass a script.
pub trait ServerHttp: Send + Sync {
    fn get(&self, url: &str, authorization: Option<&str>, timeout: Duration) -> Option<ServerReply>;
}

/// [`ServerHttp`] over the network.
#[derive(Debug, Default, Clone, Copy)]
pub struct FetchServer;

impl ServerHttp for FetchServer {
    fn get(&self, url: &str, authorization: Option<&str>, timeout: Duration) -> Option<ServerReply> {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(timeout))
            .user_agent("node")
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let mut request = agent.get(url);
        if let Some(authorization) = authorization {
            request = request.header("authorization", authorization);
        }
        let mut response = request.call().ok()?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            return None;
        }
        let text = response.body_mut().read_to_string().unwrap_or_default();
        Some(ServerReply { status, text })
    }
}

enum RequestFailure {
    Unreachable,
    Unauthorized,
    Other,
}

/// `OpenCodeRemoteHttp.request("GET", path)`: the parsed JSON (`null` for an empty body).
fn request(http: &dyn ServerHttp, base: &str, authorization: Option<&str>, path: &str) -> Result<Value, RequestFailure> {
    let reply = http.get(&format!("{base}{path}"), authorization, CHECK_TIMEOUT).ok_or(RequestFailure::Unreachable)?;
    if reply.status == 401 || reply.status == 403 {
        return Err(RequestFailure::Unauthorized);
    }
    let parsed = if reply.text.is_empty() { None } else { codebot_line_json::parse_value(reply.text.as_bytes()).ok() };
    if !(200..300).contains(&reply.status) {
        return Err(RequestFailure::Other);
    }
    if !reply.text.is_empty() && parsed.is_none() {
        return Err(RequestFailure::Other);
    }
    Ok(parsed.unwrap_or(Value::Null))
}

fn version_of(info: &Value) -> Option<String> {
    info.get("version")?.as_str().map(str::to_string)
}

/// `checkOpenCodeServer(input)`: `OpenCodeServerCheck` `{ status, version }`. `input.username` is already the
/// trimmed name or the default, and `input.password` the given or the saved one.
pub fn check(input: &CheckInput, http: &dyn ServerHttp) -> Value {
    let result = |status: &str, version: Option<String>| json!({ "status": status, "version": version });
    let Some(url) = server_url(&input.url) else { return result("invalid-url", None) };
    let base = url.trim_end_matches('/').to_string();
    let authorization = input.password.as_ref().map(|password| {
        let username = if input.username.is_empty() { DEFAULT_USERNAME } else { &input.username };
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}")))
    });
    match request(http, &base, authorization.as_deref(), "/api/info") {
        Ok(info) => match version_of(&info) {
            None => result("not-opencode", None),
            Some(version) => {
                let status = if version_supported(&version) { "connected" } else { "outdated" };
                result(status, Some(version))
            }
        },
        Err(RequestFailure::Unauthorized) => result("unauthorized", None),
        Err(RequestFailure::Unreachable) => result("unreachable", None),
        Err(RequestFailure::Other) => {
            let legacy = request(http, &base, authorization.as_deref(), "/global/health").ok();
            match legacy.as_ref().and_then(version_of) {
                Some(version) => result("outdated", Some(version)),
                None => result("not-opencode", None),
            }
        }
    }
}
