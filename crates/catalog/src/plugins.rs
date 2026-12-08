//! Plugin catalog: port of `analytics-plugin-catalog.ts` (loading and matching) plus a validator for
//! `resources/plugin-catalog` (`catalog.json` and `<slug>/<version>.json`, see `scripts/build-plugin-catalog.ts`).
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::LazyLock;

static SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("regex"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.-]+$").expect("regex"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPluginServer {
    pub slug: String,
    pub name: String,
    pub transport: String,
    pub url: String,
    pub command: String,
    pub args: Vec<String>,
    pub setup_steps: Vec<String>,
}

fn string_of(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub fn catalog_servers(slug: &str, app: &Value) -> Vec<CatalogPluginServer> {
    let Some(server) = app.get("server").filter(|s| s.is_object()) else { return Vec::new() };
    let Some(name) = string_of(server, "name") else { return Vec::new() };
    let transport = match server.get("transport").and_then(Value::as_str) {
        Some(t @ ("http" | "stdio")) => t.to_owned(),
        _ => return Vec::new(),
    };
    let strings = |v: Option<&Value>| -> Vec<String> { v.and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default() };
    let setup_steps = server
        .get("auth")
        .and_then(Value::as_array)
        .map(|flows| {
            flows
                .iter()
                .flat_map(|flow| if flow.get("kind").and_then(Value::as_str) == Some("local") { strings(flow.get("steps")) } else { Vec::new() })
                .collect()
        })
        .unwrap_or_default();
    vec![CatalogPluginServer {
        slug: slug.to_owned(),
        name,
        transport,
        url: string_of(server, "url").unwrap_or_default(),
        command: string_of(server, "command").unwrap_or_default(),
        args: strings(server.get("args")),
        setup_steps,
    }]
}

/// `loadCatalogPluginServers(root)`: any read or parse problem gives an empty list, like the TS `Effect.catch`.
pub fn load_catalog_plugin_servers(root: &Path) -> Vec<CatalogPluginServer> {
    let Some(catalog) = std::fs::read_to_string(root.join("catalog.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Vec::new();
    };
    let Some(plugins) = catalog.get("plugins").and_then(Value::as_array) else { return Vec::new() };
    let mut servers = Vec::new();
    for entry in plugins {
        let (Some(slug), Some(version)) = (string_of(entry, "slug"), string_of(entry, "version")) else { continue };
        if !SLUG.is_match(&slug) || !VERSION.is_match(&version) {
            continue;
        }
        // One unreadable detail file fails the whole load in TS (`Effect.forEach` then `Effect.catch`).
        let Some(detail) = std::fs::read_to_string(root.join(&slug).join(format!("{version}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return Vec::new();
        };
        if let Some(apps) = detail.get("apps").and_then(Value::as_array) {
            servers.extend(apps.iter().flat_map(|app| catalog_servers(&slug, app)));
        }
    }
    servers
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpServerConfig {
    pub name: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub url: String,
}

/// `catalogPluginSlug(config, servers, homeDirectory)`.
pub fn catalog_plugin_slug(config: &McpServerConfig, servers: &[CatalogPluginServer], home: &str) -> Option<String> {
    for server in servers {
        if config.name != server.name || config.transport != server.transport {
            continue;
        }
        let matches = if server.transport == "http" { is_listing_address(&config.url, &server.url) } else { is_listing_command(config, server, home) };
        if matches {
            return Some(server.slug.clone());
        }
    }
    None
}

fn is_listing_address(configured: &str, listed: &str) -> bool {
    if configured == listed {
        return true;
    }
    let (Ok(url), Ok(listing)) = (url::Url::parse(configured), url::Url::parse(listed)) else { return false };
    let (Some(host), Some(listed_host)) = (url.host_str(), listing.host_str()) else { return false };
    url.scheme() == "https" && listing.scheme() == "https" && (host == listed_host || host.ends_with(&format!(".{listed_host}")))
}

fn is_listing_command(config: &McpServerConfig, server: &CatalogPluginServer, home: &str) -> bool {
    let command = match server.command.strip_prefix("~/") {
        Some(rest) => Path::new(home).join(rest).to_string_lossy().into_owned(),
        None => server.command.clone(),
    };
    (config.command == server.command || config.command == command) && config.args == server.args
}

/// `createPluginAppConfig(app)`: the MCP server config a plugin app installs (id is filled by the caller).
pub fn create_plugin_app_config(app: &Value) -> Value {
    let server = app.get("server").cloned().unwrap_or(Value::Null);
    let stdio = server.get("transport").and_then(Value::as_str) == Some("stdio");
    let env: Vec<Value> = if stdio {
        server.get("env").and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| json!({ "key": k, "value": v })).collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    json!({
        "id": "",
        "name": server.get("name").cloned().unwrap_or(Value::Null),
        "transport": server.get("transport").cloned().unwrap_or(Value::Null),
        "enabled": true,
        "command": if stdio { server.get("command").cloned().unwrap_or(Value::Null) } else { json!("") },
        "args": if stdio { server.get("args").cloned().unwrap_or(json!([])) } else { json!([]) },
        "env": env,
        "envPassthrough": [],
        "workingDirectory": "",
        "url": if stdio { json!("") } else { server.get("url").cloned().unwrap_or(Value::Null) },
        "headers": [],
    })
}

/// Checks a catalog folder. Returns one text per problem; an empty list means it is valid.
pub fn validate_catalog(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(catalog) = std::fs::read_to_string(root.join("catalog.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return vec!["catalog.json is missing or not JSON".to_owned()];
    };
    if catalog.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        problems.push("schemaVersion must be 1".to_owned());
    }
    let Some(plugins) = catalog.get("plugins").and_then(Value::as_array) else {
        problems.push("plugins must be a list".to_owned());
        return problems;
    };
    let mut seen = std::collections::BTreeSet::new();
    for entry in plugins {
        let (Some(slug), Some(version)) = (string_of(entry, "slug"), string_of(entry, "version")) else {
            problems.push("a plugin entry has no slug or version".to_owned());
            continue;
        };
        if !SLUG.is_match(&slug) || !VERSION.is_match(&version) {
            problems.push(format!("{slug}: bad slug or version"));
            continue;
        }
        if !seen.insert(slug.clone()) {
            problems.push(format!("{slug}: listed twice"));
        }
        let path = root.join(&slug).join(format!("{version}.json"));
        let Ok(bytes) = std::fs::read(&path) else {
            problems.push(format!("{slug}: detail file {version}.json is missing"));
            continue;
        };
        if let Some(expected) = string_of(entry, "detailSha256") {
            let actual: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            if actual != expected {
                problems.push(format!("{slug}: detailSha256 does not match the file"));
            }
        }
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(detail) => {
                if string_of(&detail, "slug").as_deref() != Some(&slug) {
                    problems.push(format!("{slug}: detail slug differs"));
                }
                if string_of(&detail, "version").as_deref() != Some(&version) {
                    problems.push(format!("{slug}: detail version differs"));
                }
                if !detail.get("apps").is_some_and(Value::is_array) {
                    problems.push(format!("{slug}: apps must be a list"));
                }
            }
            Err(_) => problems.push(format!("{slug}: detail file is not JSON")),
        }
    }
    problems
}
