//! The GitHub part of the relay socket (src/main/github-relay.ts): the repositories the workflows follow hold the
//! socket's GitHub route, the route ticket is issued with the GitHub connector's token, and the deliveries go to the
//! workflows (`receiveGitHubDelivery`).
use codebot_messaging::ingress::{Ingress, Release};
use codebot_messaging::relay::ingress::{GithubDelivery, GithubHandler, RelayIngress};
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::bindings::Bindings;
use crate::error::{AppError, AppResult};

/// `githubToken()`: the GitHub connector's access token (`None`: GitHub is not connected).
pub type GitHubToken = Arc<dyn Fn() -> BoxFuture<'static, Result<Option<String>, String>> + Send + Sync>;

/// `GitHub is not connected.`
pub const GITHUB_NOT_CONNECTED: &str = "GitHub is not connected.";

#[derive(Default)]
struct State {
    /// Lower case, sorted, without duplicates.
    repositories: Vec<String>,
    release: Option<Release>,
    /// `GitHubRouteTicketRepository` by its lower-case full name.
    routed: HashMap<String, Value>,
}

/// `GitHubRelay`.
pub struct GitHubRelay {
    ingress: RelayIngress,
    bindings: Arc<Bindings>,
    token: RwLock<Option<GitHubToken>>,
    state: Mutex<State>,
}

impl GitHubRelay {
    pub(crate) fn new(ingress: RelayIngress, bindings: Arc<Bindings>) -> Self {
        Self { ingress, bindings, token: RwLock::new(None), state: Mutex::default() }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The GitHub connector's token (`options.githubToken`). Until it is set, GitHub is not connected.
    pub fn set_token(&self, token: Option<GitHubToken>) {
        *self.token.write().unwrap_or_else(PoisonError::into_inner) = token;
    }

    /// `setRepositories(names)`: the first repository holds the socket's GitHub route, a changed list opens the
    /// socket again (a new route ticket), an empty list lets the route go.
    pub fn set_repositories(&self, names: &[String]) {
        let mut next: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
        next.sort();
        next.dedup();
        let reconnect = {
            let mut state = self.state();
            let changed = next != state.repositories;
            state.repositories = next;
            if state.repositories.is_empty() {
                let release = state.release.take();
                state.routed.clear();
                drop(state);
                drop(release);
                return;
            }
            if state.release.is_none() {
                state.release = Some(self.ingress.acquire_github());
                false
            } else {
                changed
            }
        };
        if reconnect {
            self.ingress.reconnect();
        }
    }

    /// The repositories held now (lower case, sorted).
    pub fn repositories(&self) -> Vec<String> {
        self.state().repositories.clone()
    }

    /// `connected()`: the relay takes this host's GitHub deliveries now.
    pub fn connected(&self) -> bool {
        self.ingress.github_ready()
    }

    /// `routed(fullName)`: the repository as the last route ticket listed it.
    pub fn routed(&self, full_name: &str) -> Option<Value> {
        self.state().routed.get(&full_name.to_lowercase()).cloned()
    }

    /// `handle(handler)`: where the GitHub deliveries and the times without them go.
    pub fn handle(&self, handler: Option<Arc<dyn GithubHandler>>) {
        self.ingress.handle_github(handler);
    }

    /// `stop()`.
    pub fn stop(&self) {
        self.set_repositories(&[]);
        self.handle(None);
    }

    /// `issueRoute(hostId)`: the route ticket for the held repositories, with the GitHub token.
    pub async fn issue_route(&self, host_id: &str) -> AppResult<String> {
        let repositories = self.state().repositories.clone();
        let token = self.token.read().unwrap_or_else(PoisonError::into_inner).clone();
        let token = match token {
            Some(token) => token().await.map_err(AppError::new)?,
            None => None,
        };
        let Some(token) = token else { return Err(AppError::new(GITHUB_NOT_CONNECTED)) };
        let issued = self.bindings.github_route(host_id, &token, &repositories).await?;
        let (ticket, routed) = decode_ticket(&issued)?;
        self.state().routed = routed;
        Ok(ticket)
    }
}

/// `GitHubRouteTicket`: `{ ticket, repositories: [{ fullName, ... }] }` (the account decoded it).
fn decode_ticket(value: &Value) -> AppResult<(String, HashMap<String, Value>)> {
    let ticket = value.get("ticket").and_then(Value::as_str).ok_or_else(|| AppError::new("Invalid GitHub route."))?;
    let repositories = value
        .get("repositories")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::new("The GitHub route has no repository list."))?;
    let routed = repositories
        .iter()
        .filter_map(|repository| {
            let name = repository.get("fullName")?.as_str()?;
            Some((name.to_lowercase(), repository.clone()))
        })
        .collect();
    Ok((ticket.to_owned(), routed))
}

/// What `receiveGitHubDelivery` needs of the workflows (`Pick<WorkflowsHandle, "receiveGitHub">`).
pub trait GitHubWorkflows: Send + Sync {
    /// `receiveGitHub({ event, deliveryId, body })`: the `kind` of the answer (`saved`, ...).
    fn receive_github(
        &self,
        event: String,
        delivery_id: String,
        body: Value,
    ) -> BoxFuture<'static, Result<String, String>>;
    /// `githubOffline(from, to)` (ms since the epoch).
    fn github_offline(&self, from: u64, to: u64) -> BoxFuture<'static, Result<(), String>>;
}

/// `receiveGitHubDelivery`: a body that is not JSON is 400, a saved delivery 202, anything else 404.
pub async fn receive_github_delivery(workflows: &dyn GitHubWorkflows, delivery: GithubDelivery) -> Result<u16, String> {
    let Ok(body) = serde_json::from_slice::<Value>(&delivery.body) else { return Ok(400) };
    let kind = workflows.receive_github(delivery.event, delivery.delivery_id, body).await?;
    Ok(if kind == "saved" { 202 } else { 404 })
}

/// The handler of `githubRelay.handle({ deliver, offline })` in `application-services.ts` over the workflows.
pub struct WorkflowsGitHubHandler(pub Arc<dyn GitHubWorkflows>);

impl GithubHandler for WorkflowsGitHubHandler {
    fn deliver(&self, delivery: GithubDelivery) -> BoxFuture<'static, u16> {
        let workflows = Arc::clone(&self.0);
        Box::pin(async move {
            match receive_github_delivery(workflows.as_ref(), delivery).await {
                Ok(status) => status,
                // The TypeScript handler fails: the ingress answers the relay 500.
                Err(error) => {
                    tracing::warn!(%error, "A GitHub delivery could not be received.");
                    500
                }
            }
        })
    }

    fn offline(&self, from: u64, to: u64) -> BoxFuture<'static, ()> {
        let workflows = Arc::clone(&self.0);
        Box::pin(async move {
            if let Err(cause) = workflows.github_offline(from, to).await {
                tracing::warn!(%cause, "The time without GitHub events was not recorded.");
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Workflows(Mutex<Vec<(String, String, Value)>>, &'static str);

    impl GitHubWorkflows for Workflows {
        fn receive_github(
            &self,
            event: String,
            delivery_id: String,
            body: Value,
        ) -> BoxFuture<'static, Result<String, String>> {
            self.0.lock().unwrap().push((event, delivery_id, body));
            let kind = self.1.to_owned();
            Box::pin(async move { Ok(kind) })
        }
        fn github_offline(&self, _from: u64, _to: u64) -> BoxFuture<'static, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn delivery(body: &str) -> GithubDelivery {
        GithubDelivery { event: "push".into(), delivery_id: "d1".into(), body: body.as_bytes().to_vec() }
    }

    #[tokio::test]
    async fn a_delivery_is_400_when_not_json_202_when_saved_and_404_otherwise() {
        let saved = Workflows(Mutex::default(), "saved");
        assert_eq!(receive_github_delivery(&saved, delivery("{not json")).await, Ok(400));
        assert!(saved.0.lock().unwrap().is_empty());
        assert_eq!(receive_github_delivery(&saved, delivery(r#"{"a":1}"#)).await, Ok(202));
        assert_eq!(saved.0.lock().unwrap()[0], ("push".into(), "d1".into(), json!({ "a": 1 })));
        let ignored = Workflows(Mutex::default(), "ignored");
        assert_eq!(receive_github_delivery(&ignored, delivery("[]")).await, Ok(404));
    }

    /// A relay over the app's account (signed out: the socket never opens) and the bindings' test doubles.
    fn relay(folder: &std::path::Path) -> (Arc<GitHubRelay>, Arc<crate::relay::AppRelayAccount>, Arc<Bindings>) {
        let bindings = Arc::new(Bindings::new(codebot_app_services::AppServices::default()));
        let slot = Arc::new(std::sync::OnceLock::new());
        let account = Arc::new(crate::relay::AppRelayAccount::new(
            Arc::clone(&bindings),
            folder.to_path_buf(),
            Arc::new(codebot_services::FakeCipher { persist: true }),
            None,
            Arc::clone(&slot),
        ));
        let ingress =
            RelayIngress::new(Arc::clone(&account) as Arc<dyn codebot_messaging::relay::account::RelayAccount>);
        let github = Arc::new(GitHubRelay::new(ingress, Arc::clone(&bindings)));
        let _ = slot.set(Arc::downgrade(&github));
        (github, account, bindings)
    }

    #[tokio::test]
    async fn the_route_is_issued_for_the_held_repositories_with_the_github_token() {
        use codebot_messaging::relay::account::RelayAccount;
        let folder = tempfile::tempdir().unwrap();
        let (github, account, bindings) = relay(folder.path());
        github.set_repositories(&["Owner/B".into(), "owner/a".into(), "OWNER/b".into()]);
        assert_eq!(github.repositories(), ["owner/a", "owner/b"]);
        assert!(!github.connected());
        // No token: GitHub is not connected (the relay account's answer too).
        assert_eq!(github.issue_route("host-1").await.unwrap_err().message, GITHUB_NOT_CONNECTED);
        assert_eq!(account.github_route("host-1").await.unwrap_err(), GITHUB_NOT_CONNECTED);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&asked);
        *bindings.test.routes.lock().unwrap() = Some(Arc::new(move |route: &str, host_id: &str| {
            noted.lock().unwrap().push(format!("{route} {host_id}"));
            Ok(json!({ "ticket": "ticket-1", "repositories": [{ "fullName": "Owner/A", "id": 7 }] }))
        }));
        let token: GitHubToken = Arc::new(|| Box::pin(async { Ok(None) }));
        github.set_token(Some(token));
        assert_eq!(github.issue_route("host-1").await.unwrap_err().message, GITHUB_NOT_CONNECTED);
        let token: GitHubToken = Arc::new(|| Box::pin(async { Ok(Some("gho_token".to_owned())) }));
        github.set_token(Some(token));
        assert_eq!(account.github_route("host-1").await.unwrap(), "ticket-1");
        assert_eq!(*asked.lock().unwrap(), ["github host-1"]);
        assert_eq!(github.routed("OWNER/a").unwrap()["id"], 7);
        assert!(github.routed("owner/b").is_none());
        // No repository: the route goes, and so does the routed list.
        github.set_repositories(&[]);
        assert!(github.repositories().is_empty());
        assert!(github.routed("owner/a").is_none());
        github.stop();
    }

    #[test]
    fn a_route_ticket_keys_its_repositories_by_lower_case_name() {
        let (ticket, routed) = decode_ticket(&json!({
            "ticket": "t",
            "repositories": [{ "fullName": "Owner/Repo", "id": 1 }],
        }))
        .unwrap();
        assert_eq!(ticket, "t");
        assert_eq!(routed["owner/repo"], json!({ "fullName": "Owner/Repo", "id": 1 }));
        assert_eq!(
            decode_ticket(&json!({ "ticket": "t" })).unwrap_err().message,
            "The GitHub route has no repository list."
        );
    }
}
