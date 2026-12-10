//! `createModelReasoningSupport` (src/main/model-reasoning-probe.ts): for the custom endpoints of the OpenCode harness
//! that are Ollama servers, the models that cannot think (no `thinking` capability), so that OpenCode does not ask
//! them for reasoning.
use crate::http::{HttpClient, Request};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const SHOW_BODY_LIMIT: usize = 4 * 1024 * 1024;
const REASONING_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const SHOW_CONCURRENCY: usize = 4;

/// `MODEL_REASONING_RETRY_WAITS_MS`.
pub const RETRY_WAITS: [Duration; 4] =
    [Duration::ZERO, Duration::from_secs(5), Duration::from_secs(20), Duration::from_secs(60)];

/// The answer of a probe: the models without reasoning, not an Ollama server (`None`), or no answer in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Models(Vec<String>),
    NotOllama,
    Unreachable,
}

/// `ReasoningUnknown`: `unreachable` when the server did not answer.
struct Unknown {
    unreachable: bool,
}

/// `ollamaRoot(baseUrl)`.
fn ollama_root(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    let root = path.strip_suffix("/v1")?;
    Some(format!("{}{root}", url.origin().ascii_serialization()))
}

/// `new Headers(...)` with `set`: a later value replaces an earlier one of the same name (any case).
fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
    headers.push((name.to_owned(), value.to_owned()));
}

async fn read_json(http: &HttpClient, url: String, headers: &[(String, String)], body: Option<String>) -> Result<Map<String, Value>, Unknown> {
    let request = Request {
        url,
        headers: headers.to_vec(),
        manual_redirect: true,
        method: Some(if body.is_some() { "POST" } else { "GET" }.to_owned()),
        body: body.map(String::into_bytes),
        ..Request::default()
    };
    let mut response = http.fetch(request).await.map_err(|_| Unknown { unreachable: true })?;
    let refused = || Unknown { unreachable: false };
    if !response.ok() {
        response.cancel_body();
        return Err(refused());
    }
    let body = read_limited_body_bytes(&mut response).await.map_err(|_| refused())?;
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&body)).map_err(|_| refused())?;
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(refused()),
    }
}

/// `readLimitedBody(response, SHOW_BODY_LIMIT, refused)` of `backend/limited-body.ts`.
async fn read_limited_body_bytes(response: &mut crate::http::Response) -> Result<Vec<u8>, ()> {
    let mut body = Vec::new();
    loop {
        match response.chunk(None).await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > SHOW_BODY_LIMIT {
                    response.cancel_body();
                    return Err(());
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(_) => return Err(()),
        }
    }
}

/// `probeModelsWithoutReasoning(target, models)`.
pub async fn probe_models_without_reasoning(http: &HttpClient, config: &Value, models: &[String]) -> Probe {
    let Some(root) = config.get("baseUrl").and_then(Value::as_str).and_then(ollama_root) else { return Probe::NotOllama };
    let mut headers = vec![("Accept".to_owned(), "application/json".to_owned()), ("Content-Type".to_owned(), "application/json".to_owned())];
    for header in config.get("headers").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(name), Some(value)) = (header.get("name").and_then(Value::as_str), header.get("value").and_then(Value::as_str)) {
            set_header(&mut headers, name, value);
        }
    }
    if let Some(key) = config.get("apiKey").and_then(Value::as_str).filter(|key| !key.is_empty()) {
        set_header(&mut headers, "Authorization", &format!("Bearer {key}"));
    }
    let work = async {
        let version = read_json(http, format!("{root}/api/version"), &headers, None).await?;
        if !version.get("version").is_some_and(Value::is_string) {
            return Ok(Probe::NotOllama);
        }
        let mut found = Vec::new();
        for batch in models.chunks(SHOW_CONCURRENCY) {
            let shows = batch.iter().map(|model| {
                let body = serde_json::json!({ "model": model }).to_string();
                let (url, headers) = (format!("{root}/api/show"), &headers);
                async move {
                    match read_json(http, url, headers, Some(body)).await {
                        Ok(shown) => shown
                            .get("capabilities")
                            .and_then(Value::as_array)
                            .is_some_and(|capabilities| !capabilities.iter().any(|capability| capability == "thinking")),
                        Err(_) => false,
                    }
                }
            });
            for (model, without) in batch.iter().zip(crate::descriptors::join_all(shows.collect()).await) {
                if without {
                    found.push(model.clone());
                }
            }
        }
        Ok::<Probe, Unknown>(Probe::Models(found))
    };
    match tokio::time::timeout(REASONING_PROBE_TIMEOUT, work).await {
        Ok(Ok(probe)) => probe,
        Ok(Err(unknown)) if unknown.unreachable => Probe::Unreachable,
        Ok(Err(_)) => Probe::NotOllama,
        Err(_) => Probe::Unreachable,
    }
}

type Configs = Arc<dyn Fn() -> Vec<Value> + Send + Sync>;

#[derive(Default)]
struct Known {
    models: BTreeMap<String, Vec<String>>,
    latest: u64,
}

/// `ModelReasoningSupport`.
#[derive(Clone)]
pub struct ModelReasoningSupport {
    source: Configs,
    http: HttpClient,
    known: Arc<Mutex<Known>>,
}

fn key(config: &Value) -> String {
    let text = |name: &str| config.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    format!("{}\n{}", text("id"), text("baseUrl"))
}

impl ModelReasoningSupport {
    pub fn new(source: Configs, http: HttpClient) -> Self {
        Self { source, http, known: Arc::default() }
    }

    /// `configs()`: the endpoint configs with `withoutReasoning` (the models that cannot think) where known.
    pub fn configs(&self) -> Vec<Value> {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        (self.source)()
            .into_iter()
            .map(|mut config| {
                if let Some(models) = known.models.get(&key(&config)).filter(|models| !models.is_empty())
                    && let Value::Object(object) = &mut config
                {
                    object.insert("withoutReasoning".into(), Value::from(models.clone()));
                }
                config
            })
            .collect()
    }

    /// `refresh()`: `(changed, unreachable)`.
    pub async fn refresh(&self) -> (bool, bool) {
        let run = {
            let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            known.latest += 1;
            known.latest
        };
        let configs: Vec<Value> = (self.source)()
            .into_iter()
            .filter(|config| config.get("harness").and_then(Value::as_str).unwrap_or("opencode") == "opencode")
            .collect();
        let probes = configs.iter().map(|config| async move {
            let models: Vec<String> = config
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|model| model.get("reasoningEfforts").is_none())
                .filter_map(|model| model.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            if models.is_empty() { Probe::Models(Vec::new()) } else { probe_models_without_reasoning(&self.http, config, &models).await }
        });
        let answers = crate::descriptors::join_all(probes.collect()).await;
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if run != known.latest {
            return (false, false);
        }
        let mut unreachable = false;
        let mut next = BTreeMap::new();
        for (config, answer) in configs.iter().zip(answers) {
            let key = key(config);
            let ids = match answer {
                Probe::Models(ids) => ids,
                Probe::Unreachable => {
                    unreachable = true;
                    known.models.get(&key).cloned().unwrap_or_default()
                }
                Probe::NotOllama => known.models.get(&key).cloned().unwrap_or_default(),
            };
            if !ids.is_empty() {
                next.insert(key, ids);
            }
        }
        let changed = next != known.models;
        known.models = next;
        (changed, unreachable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::mock::{Answer, Server};
    use serde_json::json;

    #[test]
    fn ollama_roots() {
        assert_eq!(ollama_root("http://127.0.0.1:11434/v1/").as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(ollama_root("https://example.com/api/v1").as_deref(), Some("https://example.com/api"));
        assert_eq!(ollama_root("http://127.0.0.1:11434/"), None);
    }

    #[tokio::test]
    async fn models_that_cannot_think_are_found() {
        let server = Server::start(Arc::new(|seen| {
            if seen.path.ends_with("/api/version") {
                return Answer::new(200, r#"{"version":"0.9.0"}"#);
            }
            if seen.body.contains("qwen") { Answer::new(200, r#"{"capabilities":["completion","thinking"]}"#) } else { Answer::new(200, r#"{"capabilities":["completion"]}"#) }
        }))
        .await;
        let http = HttpClient::new(Some(server.rewrite()));
        let configs = Arc::new(|| {
            vec![json!({ "id": "lab", "baseUrl": "https://ollama.test/v1", "apiKey": "k", "headers": [], "harness": "opencode",
                "models": [{ "id": "qwen3" }, { "id": "llama3" }, { "id": "set", "reasoningEfforts": ["low"] }] })]
        });
        let support = ModelReasoningSupport::new(configs, http);
        assert_eq!(support.refresh().await, (true, false));
        assert_eq!(support.configs()[0]["withoutReasoning"], json!(["llama3"]));
        assert_eq!(support.refresh().await, (false, false));
        let seen = server.requests();
        assert_eq!(seen[0].header("authorization"), Some("Bearer k"));
    }
}
