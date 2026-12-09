//! Sign-in of hosted pages in a real Chrome: a site's HTTP sign-in (Basic) through `siteSignIn`, `httpSignInAnswer` and the
//! `tab.httpSignIn` event, and cookies of a sign-in through `signInCookies`.
mod common;
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc::Receiver,
    task::JoinHandle,
};

/// `/x` wants Basic `ann:pw` (realm "vault"); `/cookie` shows the cookies it received; every other path is open.
async fn site() -> (u16, JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { break };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let signed_in = req.contains("Authorization: Basic YW5uOnB3"); // ann:pw
                let cookie = req.lines().find_map(|l| l.strip_prefix("Cookie: ")).unwrap_or("").to_string();
                let challenge = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"vault\"\r\n";
                let (head, body) = match path.as_str() {
                    "/x" if signed_in => ("HTTP/1.1 200 OK\r\n", "<title>inside</title>welcome".to_string()),
                    "/x" => (challenge, "<title>denied</title>please sign in".to_string()),
                    "/cookie" => ("HTTP/1.1 200 OK\r\n", format!("<title>cookies</title>{cookie}")),
                    _ => ("HTTP/1.1 200 OK\r\n", "<title>plain</title>open".to_string()),
                };
                let _ = s
                    .write_all(format!("{head}Content-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            });
        }
    });
    (port, task)
}

/// The next `kind` event of the host (others are skipped), or None after `ms`.
async fn event(rx: &mut Receiver<Value>, kind: &str, ms: u64) -> Option<Value> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(v)) if v["payload"]["kind"] == json!(kind) => return Some(v["payload"].clone()),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

async fn title(host: &Arc<codebot_browser::host::Host>, tab: &str) -> String {
    host.handle("url", json!({"tabId": tab})).await.unwrap()["title"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_site_sign_in_is_cancelled_reported_answered_and_refused() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, _root, mut rx) = host("signin", json!({"siteSignIn": true})).await;
    let (port, server) = site().await;
    let origin = format!("http://127.0.0.1:{port}");
    let url = format!("{origin}/x");
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap()["tabId"].as_str().unwrap().to_string();

    // 1. No answer yet: the site's own page is shown and the app is told, after the page has loaded.
    host.handle("navigate", json!({"tabId": tab, "url": url})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "denied");
    let first = event(&mut rx, "tab.httpSignIn", 5000).await.expect("the sign-in is reported");
    assert_eq!(first["tabId"], json!(tab));
    assert_eq!(first["origin"], json!(origin));
    assert_eq!(first["scheme"], json!("basic"));
    assert_eq!(first["realm"], json!("vault"));
    assert_eq!(first["url"], json!(url));
    assert_eq!(first["refused"], json!(false));

    // 2. A wrong answer: the site asks again for the same request, the app is told it was refused.
    let answer = |password: &str| json!({"tabId": tab, "origin": origin, "realm": "vault", "username": "ann", "password": password});
    host.handle("httpSignInAnswer", answer("wrong")).await.unwrap();
    host.handle("reload", json!({"tabId": tab})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "denied");
    let second = event(&mut rx, "tab.httpSignIn", 5000).await.expect("the refusal is reported");
    assert_eq!(second["refused"], json!(true), "{second}");

    // 3. The answer is used up by one challenge: a reload without a new answer asks again, not refused.
    host.handle("reload", json!({"tabId": tab})).await.unwrap();
    let third = event(&mut rx, "tab.httpSignIn", 5000).await.expect("asked again");
    assert_eq!(third["refused"], json!(false));

    // 4. The right answer signs in; nothing is reported.
    host.handle("httpSignInAnswer", answer("pw")).await.unwrap();
    host.handle("reload", json!({"tabId": tab})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "inside");
    assert!(event(&mut rx, "tab.httpSignIn", 700).await.is_none());
    // The browser remembers the credentials for the site, as Electron does.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/plain")})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab, "url": url})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "inside");

    server.abort();
    host.handle("close", json!({})).await.ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_for_another_realm_is_used_up_and_the_secret_guard_keeps_the_sign_in() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, _root, mut rx) = host("signin-other", json!({"siteSignIn": true})).await;
    let (port, server) = site().await;
    let origin = format!("http://127.0.0.1:{port}");
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap()["tabId"].as_str().unwrap().to_string();

    // An answer for another realm does not sign in, and it is gone after the challenge.
    host.handle("httpSignInAnswer", json!({"tabId": tab, "origin": origin, "realm": "other", "username": "ann", "password": "pw"})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/x")})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "denied");
    assert!(event(&mut rx, "tab.httpSignIn", 5000).await.is_some());

    // The page that asked is gone: a plain page asks nothing, and its documents are only paused and continued.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/img-less")})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "plain");
    assert!(event(&mut rx, "tab.httpSignIn", 700).await.is_none());

    // The secret guard of a submit turns its own `Fetch` on and off without losing the sign-in.
    host.handle("secretGuardStart", json!({"tabId": tab, "secrets": ["never-in-an-address"]})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/plain")})).await.unwrap();
    assert_eq!(title(&host, &tab).await, "plain");
    // A document request that carries the secret is still refused (the tab's own `Fetch` does it), the page stays.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/plain?q=never-in-an-address")})).await.ok();
    assert_eq!(title(&host, &tab).await, "plain");
    assert_eq!(host.handle("secretGuardEnd", json!({"tabId": tab})).await.unwrap()["leaked"], json!(true));
    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/x")})).await.unwrap();
    assert!(event(&mut rx, "tab.httpSignIn", 5000).await.is_some(), "still answered after the guard");

    server.abort();
    host.handle("close", json!({})).await.ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_option_nothing_is_paused_or_reported() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, _root, mut rx) = host("signin-off", json!({})).await;
    let (port, server) = site().await;
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap()["tabId"].as_str().unwrap().to_string();
    // Chrome's own handling in a headless browser: the sign-in is refused, no event of ours.
    host.handle("navigate", json!({"tabId": tab, "url": format!("http://127.0.0.1:{port}/x")})).await.ok();
    assert!(event(&mut rx, "tab.httpSignIn", 700).await.is_none());
    server.abort();
    host.handle("close", json!({})).await.ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cookies_of_a_sign_in_are_set_and_counted() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, _root, _rx) = host("signin-cookies", json!({})).await;
    let (port, server) = site().await;
    let origin = format!("http://127.0.0.1:{port}");
    let tab = host.handle("openTab", json!({"url": format!("{origin}/plain")})).await.unwrap()["tabId"].as_str().unwrap().to_string();
    let cookie = |name: &str, extra: Value| {
        let mut c = json!({"name": name, "value": format!("v-{name}"), "domain": "127.0.0.1", "path": "/", "secure": false, "httpOnly": false,
                           "sameSite": "unspecified", "expirationDate": null});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            c[k] = v;
        }
        c
    };
    let result = host
        .handle(
            "signInCookies",
            json!({"tabId": tab, "cookies": [
                cookie("plain", json!({})),
                cookie("hidden", json!({"httpOnly": true, "sameSite": "lax"})),
                cookie("lasting", json!({"expirationDate": 4_102_444_800.0})),
                // SameSite=None needs Secure: Chrome refuses it, it is not counted.
                cookie("refused", json!({"sameSite": "no_restriction"})),
                // No name: not a cookie.
                json!({"value": "x", "domain": "127.0.0.1", "path": "/"}),
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(result["set"], json!(3), "{result}");

    host.handle("navigate", json!({"tabId": tab, "url": format!("{origin}/cookie")})).await.unwrap();
    let seen = host.handle("eval", json!({"tabId": tab, "expression": "document.body.textContent"})).await.unwrap()["value"].as_str().unwrap().to_string();
    for name in ["plain", "hidden", "lasting"] {
        assert!(seen.contains(&format!("{name}=v-{name}")), "{name} reaches the site: {seen}");
    }
    assert!(!seen.contains("refused"), "{seen}");
    // The script sees only the cookies that are not `HttpOnly`.
    let script = host.handle("eval", json!({"tabId": tab, "expression": "document.cookie"})).await.unwrap()["value"].as_str().unwrap().to_string();
    assert!(script.contains("plain=v-plain") && script.contains("lasting=v-lasting") && !script.contains("hidden"), "{script}");

    server.abort();
    host.handle("close", json!({})).await.ok();
}
