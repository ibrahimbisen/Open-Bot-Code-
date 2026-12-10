use super::flow::GitHubError;
use super::http::{HttpRequest, SharedHttp};
use crate::redact::register_secret;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio_util::sync::CancellationToken;

const RENEW_MARGIN_MS: f64 = 10.0 * 60_000.0;
const RETRY_MS: f64 = 15.0 * 60_000.0;

#[derive(Debug, Clone, PartialEq)]
struct BotToken {
    token: String,
    expires_at: f64,
}

#[derive(Default)]
struct State {
    by_repository: Vec<(String, BotToken)>,
    next_at: f64,
    epoch: u64,
    failure_logged: bool,
}

pub struct BotTokens {
    api_url: String,
    http: SharedHttp,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    state: Mutex<State>,
}

struct Installation {
    token: String,
    expires_at: String,
    repositories: Vec<String>,
}

fn installations(value: &Value) -> Option<Vec<Installation>> {
    let list = value.as_object()?.get("installations")?.as_array()?;
    list.iter()
        .map(|item| {
            let item = item.as_object()?;
            item.get("installationId")?.as_f64()?;
            item.get("account")?.as_str()?;
            let token = item.get("token")?.as_str().filter(|token| !token.is_empty())?.to_owned();
            let expires_at = item.get("expiresAt")?.as_str()?.to_owned();
            let repositories = item
                .get("repositories")?
                .as_array()?
                .iter()
                .map(|name| name.as_str().filter(|name| !name.is_empty()).map(str::to_owned))
                .collect::<Option<Vec<_>>>()?;
            Some(Installation { token, expires_at, repositories })
        })
        .collect()
}

pub fn api_address(api_url: &str, path: &str) -> String {
    url::Url::parse(api_url).and_then(|base| base.join(path)).map_or_else(|_| format!("{}{path}", api_url.trim_end_matches('/')), |url| url.to_string())
}

impl BotTokens {
    pub fn new(api_url: String, http: SharedHttp, now: Arc<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self { api_url, http, now, state: Mutex::new(State::default()) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn for_repository(&self, owner: &str, name: &str) -> Option<String> {
        let key = format!("{owner}/{name}").to_lowercase();
        let now = (self.now)();
        self.state().by_repository.iter().find(|(repository, _)| *repository == key).filter(|(_, entry)| entry.expires_at > now).map(|(_, entry)| entry.token.clone())
    }

    pub fn entries(&self) -> Vec<(String, String)> {
        let now = (self.now)();
        self.state().by_repository.iter().filter(|(_, entry)| entry.expires_at > now).map(|(repository, entry)| (repository.clone(), entry.token.clone())).collect()
    }

    pub fn due(&self) -> bool {
        (self.now)() >= self.state().next_at
    }

    pub fn invalidate(&self) {
        self.state().next_at = 0.0;
    }

    pub fn clear(&self) {
        let mut state = self.state();
        state.by_repository.clear();
        state.next_at = 0.0;
        state.epoch += 1;
    }

    pub async fn renew(&self, user_token: &str, signal: Option<&CancellationToken>) -> bool {
        let epoch = self.state().epoch;
        let mut refused = false;
        let outcome = self.fetch(user_token, signal, epoch, &mut refused).await;
        if let Err(error) = outcome {
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return refused;
            }
            let mut state = self.state();
            if state.epoch != epoch {
                return refused;
            }
            let now = (self.now)();
            let soonest = state.by_repository.iter().map(|(_, entry)| entry.expires_at).filter(|at| *at > now).fold(now + RETRY_MS, f64::min);
            state.next_at = soonest;
            if !state.failure_logged {
                state.failure_logged = true;
                tracing::warn!(target: "github-bot-tokens", cause = %crate::redact::redact_text(&error.message()), "The GitHub App tokens could not be renewed. Agents act on GitHub as the signed-in user.");
            }
        }
        refused
    }

    async fn fetch(&self, user_token: &str, signal: Option<&CancellationToken>, epoch: u64, refused: &mut bool) -> Result<(), GitHubError> {
        let request = HttpRequest::new("POST", api_address(&self.api_url, "/v1/github/installation-tokens"))
            .header("Authorization", format!("Bearer {user_token}"))
            .header("Accept", "application/json");
        let response = self.http.send(request, signal.cloned().unwrap_or_default()).await.map_err(|error| match error {
            super::http::HttpError::Aborted => GitHubError::Aborted,
            super::http::HttpError::Offline => GitHubError::Other("fetch failed".to_owned()),
            super::http::HttpError::Failed(detail) => GitHubError::Other(detail),
        })?;
        if self.state().epoch != epoch {
            return Ok(());
        }
        if response.status == 503 {
            let mut state = self.state();
            state.by_repository.clear();
            state.next_at = (self.now)() + RETRY_MS;
            return Ok(());
        }
        *refused = response.status == 401;
        if !response.ok() {
            return Err(GitHubError::Other(format!("The CodeBot API refused the GitHub token request (HTTP {}).", response.status)));
        }
        let json = response.json().ok_or_else(|| GitHubError::Other("Unexpected token in JSON".to_owned()))?;
        let answer = installations(&json).ok_or_else(|| GitHubError::Other("The CodeBot API sent an unexpected answer.".to_owned()))?;
        let mut state = self.state();
        if state.epoch != epoch {
            return Ok(());
        }
        let mut next: BTreeMap<String, BotToken> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for installation in answer {
            let Some(expires_at) = codebot_runtime::turn_lifecycle::util::date_parse(&installation.expires_at) else {
                continue;
            };
            register_secret(&installation.token);
            for repository in installation.repositories {
                let key = repository.to_lowercase();
                if !next.contains_key(&key) {
                    order.push(key.clone());
                }
                next.insert(key, BotToken { token: installation.token.clone(), expires_at: expires_at as f64 });
            }
        }
        let first_expiry = next.values().map(|entry| entry.expires_at).fold(f64::INFINITY, f64::min);
        state.next_at = if next.is_empty() { (self.now)() + RETRY_MS } else { first_expiry - RENEW_MARGIN_MS };
        state.by_repository = order.into_iter().filter_map(|key| next.remove(&key).map(|entry| (key, entry))).collect();
        state.failure_logged = false;
        Ok(())
    }
}
