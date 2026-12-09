//! Sign-in of a hosted page: the answer to a site's HTTP sign-in (Basic, Digest) and the cookies a sign-in brings.
//!
//! TS reference: `#siteSignIn` and `importSignIn` in `src/backend/browser-host.ts`. Electron asks the app through the `login`
//! event; here Chrome asks through `Fetch.authRequired` and the app is told through the `tab.httpSignIn` event.
//!
//! The flow, like Electron's:
//! 1. A main-frame document gets a 401 with `WWW-Authenticate: Basic|Digest`. With no answer stored, the host cancels the
//!    sign-in (the page shows the site's own 401 page) and, once that page has loaded, tells the app (`tab.httpSignIn`).
//! 2. The app asks the person, then stores the answer (`httpSignInAnswer`) and reloads the tab.
//! 3. The reload meets the same challenge, finds the answer for that origin and realm (once: it is used up), and signs in.
//!    A site that refuses the answer asks again for the same request: the event then says `refused`.

use serde_json::{Value, json};

/// What the person typed for one origin and realm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteAnswer {
    pub origin: String,
    pub realm: String,
    pub username: String,
    pub password: String,
}

/// A refused-and-cancelled challenge, reported once its page is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteChallenge {
    pub url: String,
    pub origin: String,
    /// Lower case: `basic`, `digest`, ...
    pub scheme: String,
    pub realm: String,
    /// The site refused credentials that were given for this request.
    pub refused: bool,
}

/// The `Fetch.continueWithAuth` response for a challenge of a site (not a proxy), and the challenge to report.
/// `attempts` counts the challenges seen for this request, this one included.
pub fn decide(answer: Option<SiteAnswer>, url: &str, challenge: &Value, attempts: u32) -> (Value, Option<SiteChallenge>) {
    let text = |key: &str| challenge[key].as_str().unwrap_or("").to_string();
    let (origin, realm, scheme) = (text("origin"), text("realm"), text("scheme").to_ascii_lowercase());
    if let Some(a) = answer
        && a.origin == origin
        && a.realm == realm
    {
        return (json!({"response": "ProvideCredentials", "username": a.username, "password": a.password}), None);
    }
    let seen = SiteChallenge { url: url.to_string(), origin, scheme, realm, refused: attempts > 1 };
    (json!({"response": "CancelAuth"}), Some(seen))
}

/// True when a `Fetch.authRequired` is a sign-in the person can answer: a challenge of the site itself (not a proxy) for the
/// main-frame document of the tab (`target_id` is the id of the main frame of a page target).
pub fn is_main_document_challenge(params: &Value, target_id: &str) -> bool {
    params["authChallenge"]["source"] == json!("Server")
        && params["resourceType"] == json!("Document")
        && params["frameId"].as_str() == Some(target_id)
}

/// `Network.setCookie` parameters of a cookie in the shape of the sign-in import (TS `BrowserSignInCookie`): `domain`,
/// `path`, `secure`, `httpOnly`, `sameSite` (`unspecified`, `no_restriction`, `lax`, `strict`) and `expirationDate`
/// (seconds, or null for a session cookie). The address is built like TS: the scheme from `secure`, the domain without its
/// leading dot; a domain with a leading dot also covers sub-domains.
pub fn cookie_params(cookie: &Value) -> Option<Value> {
    let name = cookie["name"].as_str()?;
    let value = cookie["value"].as_str()?;
    let domain = cookie["domain"].as_str().filter(|d| !d.is_empty())?;
    let path = cookie["path"].as_str().filter(|p| p.starts_with('/')).unwrap_or("/");
    let secure = cookie["secure"] == json!(true);
    let mut params = json!({
        "url": format!("{}://{}{}", if secure { "https" } else { "http" }, domain.trim_start_matches('.'), path),
        "name": name,
        "value": value,
        "path": path,
        "secure": secure,
        "httpOnly": cookie["httpOnly"] == json!(true),
    });
    if domain.starts_with('.') {
        params["domain"] = json!(domain);
    }
    match cookie["sameSite"].as_str() {
        Some("no_restriction") => params["sameSite"] = json!("None"),
        Some("lax") => params["sameSite"] = json!("Lax"),
        Some("strict") => params["sameSite"] = json!("Strict"),
        _ => {}
    }
    if let Some(expires) = cookie["expirationDate"].as_f64() {
        params["expires"] = json!(expires);
    }
    Some(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(origin: &str, realm: &str) -> SiteAnswer {
        SiteAnswer { origin: origin.into(), realm: realm.into(), username: "ann".into(), password: "pw".into() }
    }

    fn challenge(origin: &str, realm: &str, scheme: &str) -> Value {
        json!({"source": "Server", "origin": origin, "realm": realm, "scheme": scheme})
    }

    #[test]
    fn a_stored_answer_for_the_same_origin_and_realm_signs_in() {
        let (response, seen) = decide(Some(answer("https://a.test", "vault")), "https://a.test/x", &challenge("https://a.test", "vault", "basic"), 1);
        assert_eq!(response, json!({"response": "ProvideCredentials", "username": "ann", "password": "pw"}));
        assert_eq!(seen, None);
    }

    #[test]
    fn without_a_matching_answer_the_sign_in_is_cancelled_and_reported() {
        let page = "https://a.test/x";
        let (response, seen) = decide(None, page, &challenge("https://a.test", "vault", "Basic"), 1);
        assert_eq!(response, json!({"response": "CancelAuth"}));
        assert_eq!(
            seen,
            Some(SiteChallenge { url: page.into(), origin: "https://a.test".into(), scheme: "basic".into(), realm: "vault".into(), refused: false })
        );
        // Another realm or another origin does not use the answer.
        for (origin, realm) in [("https://a.test", "other"), ("https://b.test", "vault")] {
            let (response, seen) = decide(Some(answer("https://a.test", "vault")), page, &challenge(origin, realm, "digest"), 1);
            assert_eq!(response, json!({"response": "CancelAuth"}));
            assert_eq!(seen.map(|c| c.scheme), Some("digest".to_string()));
        }
    }

    #[test]
    fn a_second_challenge_of_the_same_request_means_the_site_refused() {
        let (_, seen) = decide(None, "https://a.test/x", &challenge("https://a.test", "vault", "basic"), 2);
        assert!(seen.unwrap().refused);
    }

    #[test]
    fn only_the_main_document_of_the_tab_is_answerable() {
        let mut p = json!({"authChallenge": {"source": "Server"}, "resourceType": "Document", "frameId": "T1"});
        assert!(is_main_document_challenge(&p, "T1"));
        assert!(!is_main_document_challenge(&p, "T2"), "a frame of another page");
        p["resourceType"] = json!("XHR");
        assert!(!is_main_document_challenge(&p, "T1"), "a sub-resource");
        p["resourceType"] = json!("Document");
        p["authChallenge"]["source"] = json!("Proxy");
        assert!(!is_main_document_challenge(&p, "T1"), "a proxy");
    }

    #[test]
    fn cookies_become_browser_cookies_like_the_ts_import() {
        let cookie = json!({"name": "sid", "value": "v", "domain": ".a.test", "path": "/app", "secure": true, "httpOnly": true,
                            "sameSite": "no_restriction", "expirationDate": 1_900_000_000.5});
        assert_eq!(
            cookie_params(&cookie).unwrap(),
            json!({"url": "https://a.test/app", "name": "sid", "value": "v", "path": "/app", "secure": true, "httpOnly": true,
                   "domain": ".a.test", "sameSite": "None", "expires": 1_900_000_000.5})
        );
        let plain = json!({"name": "n", "value": "", "domain": "a.test", "path": "/", "secure": false, "httpOnly": false,
                           "sameSite": "unspecified", "expirationDate": null});
        assert_eq!(
            cookie_params(&plain).unwrap(),
            json!({"url": "http://a.test/", "name": "n", "value": "", "path": "/", "secure": false, "httpOnly": false})
        );
        for (word, want) in [("lax", "Lax"), ("strict", "Strict")] {
            let c = json!({"name": "n", "value": "v", "domain": "a.test", "path": "/", "sameSite": word});
            assert_eq!(cookie_params(&c).unwrap()["sameSite"], json!(want));
        }
        // A path that does not start with a slash is the root; a cookie with no name or domain is refused.
        assert_eq!(cookie_params(&json!({"name": "n", "value": "v", "domain": "a.test", "path": "x"})).unwrap()["path"], json!("/"));
        assert!(cookie_params(&json!({"value": "v", "domain": "a.test"})).is_none());
        assert!(cookie_params(&json!({"name": "n", "value": "v", "domain": ""})).is_none());
    }
}
