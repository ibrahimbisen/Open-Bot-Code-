//! `LocalSignInPages` (src/main/local-sign-in-pages.ts) and the callback replay of `sign-in-relay-host.ts`: when a
//! provider's sign-in page in the browser sends its answer to a local address that this computer cannot open (another
//! user, a remote desktop), the person pastes the address of the failed page and the app delivers it.
use crate::failure::{Failure, Result};
use crate::http::{HttpClient, Request};
use codebot_app_services::AppServices;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const REPLAY_TIMEOUT: Duration = Duration::from_secs(10);
const SUCCESS_PAGE_TIMEOUT: Duration = Duration::from_secs(3);

fn param(url: &url::Url, name: &str) -> Option<String> {
    url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
}

/// `loopbackCallback(pageUrl)`: the page sends its answer to `http://127.0.0.1:<port>` or `http://localhost:<port>`.
pub fn loopback_callback(page_url: &str) -> bool {
    let Ok(page) = url::Url::parse(page_url) else { return false };
    let Some(redirect) = param(&page, "redirect_uri").filter(|redirect| !redirect.is_empty()) else { return false };
    let Ok(target) = url::Url::parse(&redirect) else { return false };
    target.scheme() == "http" && matches!(target.host_str(), Some("127.0.0.1" | "localhost")) && target.port().is_some()
}

/// `relayCallbackQuery(address, state)`: the query of a pasted callback address (`code` or `error`, and the same
/// `state` as the page).
pub fn relay_callback_query(address: &str, state: Option<&str>) -> Option<String> {
    let url = url::Url::parse(crate::versions::js_trim(address)).ok()?;
    if param(&url, "code").is_none() && param(&url, "error").is_none() {
        return None;
    }
    if let Some(state) = state
        && param(&url, "state").as_deref() != Some(state)
    {
        return None;
    }
    Some(url.query().unwrap_or_default().to_owned())
}

/// `load(address, timeout)`: `(delivered, next)`, or `None` when there was no answer in time.
async fn load(http: &HttpClient, address: &url::Url, timeout: Duration) -> Option<(bool, Option<url::Url>)> {
    let request = Request { url: address.to_string(), manual_redirect: true, timeout: Some(timeout), ..Request::default() };
    let work = async {
        let mut response = http.fetch(request).await.ok()?;
        response.cancel_body();
        let location = (300..400).contains(&response.status).then(|| response.header("location")).flatten();
        Some((response.status < 400, location.and_then(|location| address.join(&location).ok())))
    };
    tokio::time::timeout(timeout, work).await.ok().flatten()
}

/// `replaySignInCallback(query, pageUrl)`: sends the pasted answer to the sign-in's local address; true when it was
/// delivered.
pub async fn replay_sign_in_callback(http: &HttpClient, query: &str, page_url: &str) -> bool {
    if !loopback_callback(page_url) {
        return false;
    }
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    if let Some((_, code)) = pairs.iter().find(|(key, _)| key == "code")
        && !code.is_empty()
    {
        crate::secrets::register(code);
    }
    let Some(redirect) = url::Url::parse(page_url).ok().and_then(|page| param(&page, "redirect_uri")) else { return false };
    let Ok(mut address) = url::Url::parse(&redirect) else { return false };
    let search = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&pairs).finish();
    address.set_query((!search.is_empty()).then_some(search.as_str()));
    address.set_fragment(None);
    let Some((delivered, next)) = load(http, &address, REPLAY_TIMEOUT).await else { return false };
    if !delivered {
        return false;
    }
    if let Some(next) = next.filter(|next| next.origin() == address.origin()) {
        if let Some(token) = param(&next, "id_token").filter(|token| !token.is_empty()) {
            crate::secrets::register(&token);
        }
        load(http, &next, SUCCESS_PAGE_TIMEOUT).await;
    }
    true
}

/// `LocalSignInPages`.
pub struct LocalSignInPages {
    pages: Mutex<HashMap<String, String>>,
    services: AppServices,
    platform: String,
    http: HttpClient,
}

impl LocalSignInPages {
    pub fn new(services: AppServices, platform: String, http: HttpClient) -> Self {
        Self { pages: Mutex::default(), services, platform, http }
    }

    fn pages(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `opened(provider, url)`: the sign-in page that the app opened in the browser.
    pub fn opened(&self, provider: &str, url: &str) {
        let mut pages = self.pages();
        pages.remove(provider);
        if !crate::providers::browser_address_paste_supported(provider, &self.platform) || !loopback_callback(url) {
            return;
        }
        let state = url::Url::parse(url).ok().and_then(|page| param(&page, "state")).filter(|state| !state.is_empty());
        if state.is_some() {
            pages.insert(provider.to_owned(), url.to_owned());
        }
    }

    /// `forget(provider)`.
    pub fn forget(&self, provider: &str) {
        self.pages().remove(provider);
    }

    /// The `signingIn` check: the provider's row of the agent status is `connecting`.
    async fn signing_in(&self, provider: &str) -> bool {
        let Ok(status) = self.services.agents().get_status().await else { return false };
        status.get("providers").and_then(Value::as_array).is_some_and(|rows| {
            rows.iter().any(|row| {
                row.get("id").and_then(Value::as_str) == Some(provider)
                    && row.get("connectionState").and_then(Value::as_str) == Some("connecting")
            })
        })
    }

    /// `paste(provider, address)`.
    pub async fn paste(&self, provider: &str, address: &str) -> Result<()> {
        let page = self.pages().get(provider).cloned();
        let page = match page {
            Some(page) if self.signing_in(provider).await => page,
            _ => {
                self.pages().remove(provider);
                return Err(Failure::text("error.mcp.relayEnded"));
            }
        };
        let state = url::Url::parse(&page).ok().and_then(|page| param(&page, "state"));
        let Some(query) = relay_callback_query(address, state.as_deref()) else {
            return Err(Failure::text("error.mcp.relayAddressInvalid"));
        };
        if !replay_sign_in_callback(&self.http, &query, &page).await {
            return Err(Failure::text("error.mcp.relayEnded"));
        }
        self.pages().remove(provider);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::mock::{Answer, Server};
    use std::sync::Arc;

    #[test]
    fn callback_addresses() {
        let page = "https://auth.example/authorize?state=s1&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback";
        assert!(loopback_callback(page));
        assert!(!loopback_callback("https://auth.example/authorize?redirect_uri=http%3A%2F%2Flocalhost%2Fcb"));
        assert_eq!(relay_callback_query(" http://localhost:1455/auth/callback?code=c&state=s1 ", Some("s1")).as_deref(), Some("code=c&state=s1"));
        assert_eq!(relay_callback_query("http://localhost:1455/cb?code=c&state=other", Some("s1")), None);
        assert_eq!(relay_callback_query("http://localhost:1455/cb?state=s1", None), None);
    }

    #[tokio::test]
    async fn a_pasted_answer_is_delivered() {
        let server = Server::start(Arc::new(|seen| {
            if seen.path.starts_with("/auth/callback") {
                Answer::new(302, "").header("location", "/success?id_token=t")
            } else {
                Answer::new(200, "ok")
            }
        }))
        .await;
        let http = HttpClient::new(None);
        let page = format!("https://auth.example/authorize?state=s1&redirect_uri=http%3A%2F%2Flocalhost%3A{}%2Fauth%2Fcallback%23x", server.port);
        assert!(replay_sign_in_callback(&http, "code=a+b&state=s1", &page).await);
        let seen = server.requests();
        assert_eq!(seen[0].path, "/auth/callback?code=a+b&state=s1");
        assert_eq!(seen[1].path, "/success?id_token=t");
        assert!(!replay_sign_in_callback(&http, "code=c", "https://auth.example/authorize").await);
    }
}
