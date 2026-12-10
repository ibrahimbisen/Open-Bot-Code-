//! The contract helpers of the local model servers and the model server scan (`packages/contracts/src/
//! ipc-local-model-servers.ts`, `ipc-provider-detection.ts`) and `suggestServerId` (`src/main/provider-detection.ts`),
//! shared by `localModelServers` and `providerDetection`.
use codebot_host_admin::picker::ReleaseCatalog;
use codebot_provider_admin::custom::{is_new_provider_id, parse_http_url, same_origin};
use codebot_provider_admin::versions::js_trim;
use serde_json::{Map, Value, json};

/// `LOCAL_MODEL_SERVER_LIMITS`.
pub const LIMIT_SERVERS: usize = 256;
pub const LIMIT_NAME: usize = 160;
pub const LIMIT_HOST: usize = 255;
pub const LIMIT_WATCHES: usize = 16;
/// `INPUT_LIMITS.identifier`, `INPUT_LIMITS.agentName`, `CUSTOM_PROVIDER_LIMITS.baseUrl`.
pub const LIMIT_IDENTIFIER: usize = 128;
pub const LIMIT_AGENT_NAME: usize = 80;
pub const LIMIT_BASE_URL: usize = 2_048;

/// `LOCAL_MODEL_SERVER_PRODUCT_NAMES`.
pub fn product_name(kind: &str) -> Option<&'static str> {
    match kind {
        "ollama" => Some("Ollama"),
        "lmstudio" => Some("LM Studio"),
        "vllm" => Some("vLLM"),
        _ => None,
    }
}

/// The length of a JavaScript string (UTF-16 units).
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, limit)` in UTF-16 units (a surrogate pair cut in half is dropped).
pub fn js_slice(text: &str, limit: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in text.chars() {
        units += c.len_utf16();
        if units > limit {
            break;
        }
        out.push(c);
    }
    out
}

/// `suggestServerId(base, taken)`.
pub fn suggest_server_id(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let limit = LIMIT_IDENTIFIER - 4;
    let lower = base.to_lowercase();
    let mut replaced = String::new();
    let mut in_run = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            replaced.push(c);
            in_run = false;
        } else if !in_run {
            replaced.push('-');
            in_run = true;
        }
    }
    let trimmed = replaced.trim_matches('-');
    let cut: String = trimmed.chars().take(limit).collect();
    let stem = cut.trim_end_matches('-');
    let stem = if stem.is_empty() { "server" } else { stem };
    let free = |candidate: &str| !taken(candidate) && is_new_provider_id(&Value::String(candidate.to_owned()));
    if free(stem) {
        return stem.to_owned();
    }
    let mut suffix = 2u64;
    loop {
        let candidate = format!("{stem}-{suffix}");
        if free(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// `customProviderEndpointKey(baseUrl)`.
pub fn endpoint_key(base_url: &str) -> Option<String> {
    let url = parse_http_url(base_url)?;
    let hostname = url.host_str().unwrap_or_default().to_lowercase();
    let host = if matches!(hostname.as_str(), "localhost" | "127.0.0.1" | "[::1]") { "127.0.0.1".to_owned() } else { hostname };
    // The url crate leaves the default port out, as `URL.port` does.
    let port = url.port().map(|port| format!(":{port}")).unwrap_or_default();
    Some(format!("{}://{host}{port}{}", url.scheme(), url.path().trim_end_matches('/')))
}

/// `URL.host`: the host name and the port when it is not the default one.
pub fn url_host(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

const LOCAL_NAME_SUFFIXES: [&str; 8] =
    [".local", ".lan", ".home", ".internal", ".home.arpa", ".localdomain", ".localhost", ".ts.net"];

fn local_ipv4(host: &str) -> Option<bool> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 || !parts.iter().all(|part| (1..=3).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let first: u32 = parts[0].parse().unwrap_or(0);
    let second: u32 = parts[1].parse().unwrap_or(0);
    Some(
        first == 127
            || first == 10
            || first == 0
            || (first == 172 && (16..=31).contains(&second))
            || (first == 192 && second == 168)
            || (first == 169 && second == 254)
            || (first == 100 && (64..=127).contains(&second)),
    )
}

fn local_ipv6(address: &str) -> bool {
    address == "::1" || address.starts_with("fc") || address.starts_with("fd") || ["fe8", "fe9", "fea", "feb"].iter().any(|p| address.starts_with(p))
}

/// `isLocalNetworkAddress(baseUrl)`.
pub fn is_local_network_address(base_url: &str) -> bool {
    let Some(url) = parse_http_url(base_url) else { return false };
    let host = url.host_str().unwrap_or_default().to_lowercase();
    if let Some(inner) = host.strip_prefix('[') {
        return local_ipv6(inner.strip_suffix(']').unwrap_or(inner));
    }
    if let Some(local) = local_ipv4(&host) {
        return local;
    }
    !host.contains('.') || LOCAL_NAME_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
}

/// `localModelServerMonitored(settings, baseUrl)`.
pub fn monitored(settings: &Value, base_url: &str) -> bool {
    settings.get("monitored").and_then(Value::as_bool).unwrap_or_else(|| is_local_network_address(base_url))
}

/// `isGpuStatusUrl(value)`.
pub fn is_gpu_status_url(value: &str) -> bool {
    js_len(value) <= LIMIT_BASE_URL
        && parse_http_url(value).is_some_and(|url| url.username().is_empty() && url.password().is_none())
}

/// `gpuStatusKeyAllowed(settings, baseUrl)`.
pub fn gpu_status_key_allowed(settings: &Value, base_url: &str) -> bool {
    settings.get("gpuStatusUsesKey") == Some(&Value::Bool(true))
        && settings.get("gpuStatusUrl").and_then(Value::as_str).is_some_and(|gpu| same_origin(gpu, base_url))
}

/// `localModelServerDisplayUrl(value)`: the origin and the path without its last slashes.
pub fn display_url(value: &str) -> String {
    let Some(url) = parse_http_url(value) else { return value.to_owned() };
    format!("{}{}", url.origin().ascii_serialization(), url.path().trim_end_matches('/'))
}

/// The host name of a URL (`new URL(value).hostname`), empty when it is no URL.
pub fn hostname(value: &str) -> String {
    url::Url::parse(value).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default()
}

/// A JSON number as JavaScript writes it (whole numbers without `.0`).
pub fn number(value: f64) -> Value {
    codebot_services::js::number_value(value)
}

/// `{ ...model, ...lookup.limits(model.id) }` for every model without a context window (`#withLimits` of the monitor
/// and `discoverModels`).
pub fn with_limits(models: Vec<Value>, catalog: Option<&ReleaseCatalog>) -> Vec<Value> {
    let Some(catalog) = catalog.filter(|_| !models.is_empty()) else { return models };
    let lookup = catalog.lookup();
    models
        .into_iter()
        .map(|mut model| {
            if model.get("contextWindow").is_none() {
                let id = model["id"].as_str().unwrap_or_default().to_owned();
                if let (Some(limits), Some(map)) = (lookup.limits(&id), model.as_object_mut()) {
                    map.insert("contextWindow".to_owned(), number(limits.context_window));
                    match limits.max_output {
                        Some(max) => map.insert("maxOutput".to_owned(), number(max)),
                        None => map.remove("maxOutput"),
                    };
                }
            }
            model
        })
        .collect()
}

/// An object of the given fields, in order.
pub fn object(fields: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in fields {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// `value.trim()` of a JSON string.
pub fn trimmed(value: &str) -> &str {
    js_trim(value)
}

/// The JSON of a list of texts.
pub fn texts(values: &[String]) -> Value {
    json!(values)
}
