//! The ACP registry catalog: `readAcpRegistry` and `registryDownload` of `src/main/acp-registry-catalog.ts`, and
//! `registryDistributions` of `src/main/acp-registry-install.ts`.
//!
//! One difference: a catalog that is not JSON fails with the `registryInvalid` text here; Electron shows the
//! `JSON.parse` error text of its engine.
use codebot_provider_admin::http::{ChunkError, HttpClient, Request};
use codebot_provider_admin::texts::text;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

/// `ACP_REGISTRY_URL`.
pub const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
/// The largest catalog.
pub const CATALOG_LIMIT: usize = 8 * 1024 * 1024;
/// The largest binary archive.
pub const ARCHIVE_LIMIT: usize = 512 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const AGENTS_LIMIT: usize = 1_000;

const EXACT_VERSION: &str = r"v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?";
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9._-]*$").unwrap());
static ENV_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").unwrap());
static SHA256: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-fA-F0-9]{64}$").unwrap());
static NPM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)^(?:@[a-z0-9._-]+/[a-z0-9._-]+|[a-z0-9][a-z0-9._-]*)@{EXACT_VERSION}$")).unwrap()
});
fn uv_package(value: &str) -> bool {
    static PACKAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"(?i)^[a-z0-9][a-z0-9._-]*(?:@|==){EXACT_VERSION}$")).unwrap());
    PACKAGE.is_match(value)
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text(limit)`.
fn bounded(value: &Value, limit: usize) -> Option<String> {
    value.as_str().filter(|text| utf16_len(text) <= limit).map(str::to_owned)
}

/// `argument`: at most 1024 characters, no NUL, CR or LF.
fn argument(value: &Value) -> Option<String> {
    bounded(value, 1_024).filter(|text| !text.contains(['\0', '\r', '\n']))
}

/// `https`: an https address without user name or password, at most 2048 characters.
fn https(value: &Value) -> Option<String> {
    let text = bounded(value, 2_048)?;
    let url = url::Url::parse(&text).ok()?;
    (url.scheme() == "https" && url.username().is_empty() && url.password().is_none()).then_some(text)
}

/// The optional `args` and `env` of a distribution, into `out`. `None`: invalid.
fn options(source: &Map<String, Value>, out: &mut Map<String, Value>) -> Option<()> {
    if let Some(args) = source.get("args") {
        let args = args.as_array().filter(|args| args.len() <= 32)?;
        out.insert("args".into(), Value::Array(args.iter().map(argument).collect::<Option<Vec<_>>>()?.into_iter().map(Value::String).collect()));
    }
    if let Some(env) = source.get("env") {
        let env = env.as_object()?;
        let mut kept = Map::new();
        for (name, value) in env {
            // `Schema.Record` with a checked key drops the keys that fail the check; a bad value fails the agent.
            let value = argument(value)?;
            if ENV_NAME.is_match(name) {
                kept.insert(name.clone(), Value::String(value));
            }
        }
        out.insert("env".into(), Value::Object(kept));
    }
    Some(())
}

fn binary(value: &Value) -> Option<Value> {
    let source = value.as_object()?;
    let mut out = Map::new();
    out.insert("archive".into(), Value::String(https(source.get("archive")?)?));
    out.insert("cmd".into(), Value::String(argument(source.get("cmd")?)?));
    if let Some(sha) = source.get("sha256") {
        let sha = bounded(sha, 64).filter(|sha| SHA256.is_match(sha))?;
        out.insert("sha256".into(), Value::String(sha));
    }
    options(source, &mut out)?;
    Some(Value::Object(out))
}

fn package(value: &Value, valid: fn(&str) -> bool) -> Option<Value> {
    let source = value.as_object()?;
    let mut out = Map::new();
    let name = bounded(source.get("package")?, 256).filter(|name| valid(name))?;
    out.insert("package".into(), Value::String(name));
    options(source, &mut out)?;
    Some(Value::Object(out))
}

/// `RegistryAgent`: the entry with only the known fields, or `None`.
pub fn decode_agent(value: &Value) -> Option<Value> {
    let source = value.as_object()?;
    let mut out = Map::new();
    let id = bounded(source.get("id")?, 128).filter(|id| ID.is_match(id))?;
    out.insert("id".into(), Value::String(id));
    out.insert("name".into(), Value::String(bounded(source.get("name")?, 160)?));
    out.insert("version".into(), Value::String(bounded(source.get("version")?, 128)?));
    out.insert("description".into(), Value::String(bounded(source.get("description")?, 4_096)?));
    if let Some(website) = source.get("website") {
        out.insert("website".into(), Value::String(https(website)?));
    }
    if let Some(license) = source.get("license") {
        out.insert("license".into(), Value::String(bounded(license, 128)?));
    }
    let distribution = source.get("distribution")?.as_object()?;
    let mut kinds = Map::new();
    if let Some(binaries) = distribution.get("binary") {
        let mut targets = Map::new();
        for (target, value) in binaries.as_object()? {
            targets.insert(target.clone(), binary(value)?);
        }
        kinds.insert("binary".into(), Value::Object(targets));
    }
    if let Some(npx) = distribution.get("npx") {
        kinds.insert("npx".into(), package(npx, |name| NPM.is_match(name))?);
    }
    if let Some(uvx) = distribution.get("uvx") {
        kinds.insert("uvx".into(), package(uvx, uv_package)?);
    }
    out.insert("distribution".into(), Value::Object(kinds));
    Some(Value::Object(out))
}

/// The entries of a downloaded catalog: the valid ones, the first of each id.
pub fn decode_catalog(body: &[u8]) -> Result<Vec<Value>, String> {
    let invalid = || text("error.provider.registryInvalid");
    let raw: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let agents = raw.get("agents").and_then(Value::as_array).filter(|agents| agents.len() <= AGENTS_LIMIT).ok_or_else(invalid)?;
    let mut ids = HashSet::new();
    let mut entries = Vec::new();
    for candidate in agents {
        let Some(entry) = decode_agent(candidate) else { continue };
        if ids.insert(entry["id"].as_str().unwrap_or_default().to_owned()) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// `registryTarget()`: `<platform>-<arch>` with Node's platform names (`darwin`, `linux`, `windows`).
pub fn registry_target() -> String {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{platform}-{}", std::env::consts::ARCH)
}

/// `registryDistributions(agent)` for a target.
pub fn distributions(entry: &Value, target: &str) -> Vec<&'static str> {
    let distribution = &entry["distribution"];
    let mut kinds = Vec::new();
    if distribution.get("binary").and_then(|binary| binary.get(target)).is_some() {
        kinds.push("binary");
    }
    if distribution.get("npx").is_some() {
        kinds.push("npx");
    }
    if distribution.get("uvx").is_some() {
        kinds.push("uvx");
    }
    kinds
}

/// `registryDownload(url, maximum)`: GET with redirects; an answer that is not OK or that ends at an address that is
/// not https (or has a user name or password) is `registryUnavailable`, a body over `maximum` is `registryInvalid`.
pub async fn download(client: &HttpClient, url: &str, maximum: usize) -> Result<Vec<u8>, String> {
    let unavailable = || text("error.provider.registryUnavailable");
    let request = Request { url: url.to_owned(), timeout: Some(DOWNLOAD_TIMEOUT), ..Request::default() };
    let mut response = client.fetch(request).await.map_err(|error| error.into_failure().message)?;
    let end_ok = url::Url::parse(&response.url)
        .is_ok_and(|end| end.scheme() == "https" && end.username().is_empty() && end.password().is_none());
    if !response.ok() || !end_ok {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk(None).await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > maximum {
                    return Err(text("error.provider.registryInvalid"));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(bytes),
            Err(ChunkError::Fetch(error)) => return Err(error.into_failure().message),
            Err(_) => return Err(unavailable()),
        }
    }
}

/// `readAcpRegistry()`.
pub async fn read_registry(client: &HttpClient) -> Result<Vec<Value>, String> {
    decode_catalog(&download(client, REGISTRY_URL, CATALOG_LIMIT).await?)
}

/// The `AcpRegistryEntry` of a catalog entry.
pub fn entry_json(entry: &Value, target: &str, installed_version: Option<&Value>, custom_agent_id: Option<&Value>) -> Value {
    json!({
        "id": entry["id"],
        "name": entry["name"],
        "version": entry["version"],
        "description": entry["description"],
        "website": entry.get("website").cloned().unwrap_or(Value::Null),
        "license": entry.get("license").cloned().unwrap_or(Value::Null),
        "distributions": distributions(entry, target),
        "installedVersion": installed_version.cloned().unwrap_or(Value::Null),
        "customAgentId": custom_agent_id.cloned().unwrap_or(Value::Null),
    })
}
