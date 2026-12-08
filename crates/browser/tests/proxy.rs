//! Profile/proxy rules against the recorded TS output, and the SOCKS5 relay end to end (no Chrome).
mod common;
use codebot_browser::{
    profiles::*,
    relay::{Relay, RelayExitFailure, SocksExit},
};
use common::{socks_server, target_server};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn golden() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/proxy-cases.ts.json");
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

#[test]
fn proxy_address_parsing_matches_ts() {
    let g = golden();
    let mut problems = vec![];
    for c in g["addresses"].as_array().unwrap() {
        let input = c["input"].as_str().unwrap();
        let got = parse_proxy_address(input).map(|a| {
            serde_json::json!({"scheme": a.scheme.name(), "host": a.host, "port": a.port, "username": a.username, "password": a.password})
        });
        let want = if c["parsed"].is_null() {
            None
        } else {
            Some(c["parsed"].clone())
        };
        if got != want {
            problems.push(format!("{input:?}: rust={got:?} ts={want:?}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn names_hues_keys_proxy_names_match_ts() {
    let g = golden();
    for c in g["names"].as_array().unwrap() {
        let got = browser_profile_name(c["input"].as_str().unwrap());
        assert_eq!(got.as_deref(), c["name"].as_str(), "name {:?}", c["input"]);
    }
    for c in g["hues"].as_array().unwrap() {
        let used: Vec<u16> = c["used"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u16)
            .collect();
        assert_eq!(
            u64::from(next_browser_profile_hue(&used)),
            c["next"].as_u64().unwrap(),
            "hues {used:?}"
        );
    }
    for c in g["sessionKeys"].as_array().unwrap() {
        assert_eq!(
            agent_browser_session_key(c["id"].as_str().unwrap()),
            c["key"].as_str().unwrap()
        );
    }
    let parts: Vec<ProxyNameParts> = [
        ("1", ProxyScheme::Http, "h.test", 80, None),
        ("2", ProxyScheme::Http, "h.test", 8080, None),
        ("3", ProxyScheme::Socks5, "h.test", 8080, Some("u")),
        ("4", ProxyScheme::Socks5, "h.test", 8080, Some("v")),
        ("5", ProxyScheme::Socks5, "other.test", 1080, None),
    ]
    .iter()
    .map(|(id, scheme, host, port, u)| ProxyNameParts {
        id: id.to_string(),
        scheme: *scheme,
        host: host.to_string(),
        port: *port,
        username: u.map(String::from),
    })
    .collect();
    for (p, c) in parts.iter().zip(g["proxyNames"].as_array().unwrap()) {
        assert_eq!(
            proxy_name(p, &parts),
            c["name"].as_str().unwrap(),
            "proxy name {}",
            p.id
        );
    }
}

async fn read_all(s: &mut TcpStream) -> String {
    let mut out = vec![];
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_carries_http_and_tunnels_through_socks5() {
    let (socks, target) = (socks_server("u", "p").await, target_server().await);
    let exit = Arc::new(SocksExit {
        host: "127.0.0.1".into(),
        port: socks,
        username: "u".into(),
        password: "p".into(),
    });
    let relay = Relay::open(exit).await.unwrap();
    let auth = {
        use base64::Engine;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", relay.username, relay.password))
        )
    };
    let at = || TcpStream::connect(("127.0.0.1", relay.port));

    // no sign-in: 407
    let mut c = at().await.unwrap();
    c.write_all(format!("CONNECT 127.0.0.1:{target} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
        .await
        .unwrap();
    assert!(read_all(&mut c).await.starts_with("HTTP/1.1 407"));

    // garbage: 400
    let mut c = at().await.unwrap();
    c.write_all(b"NOT HTTP\r\n\r\n").await.unwrap();
    assert!(read_all(&mut c).await.starts_with("HTTP/1.1 400"));

    // CONNECT tunnel: bytes echo through the SOCKS5 server
    let mut c = at().await.unwrap();
    c.write_all(
        format!(
            "CONNECT 127.0.0.1:{target} HTTP/1.1\r\nHost: x\r\nProxy-Authorization: {auth}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = [0u8; 39];
    c.read_exact(&mut buf).await.unwrap();
    assert_eq!(
        &buf[..],
        &b"HTTP/1.1 200 Connection Established\r\n\r\n"[..39]
    );
    c.write_all(b"ping through socks").await.unwrap();
    let mut echo = [0u8; 18];
    c.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"ping through socks");
    assert_eq!(relay.exit_failure(), None);

    // plain http: absolute-form turns into origin-form, hop headers are dropped
    let mut c = at().await.unwrap();
    c.write_all(format!("GET http://127.0.0.1:{target}/a/b?q=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nProxy-Authorization: {auth}\r\nProxy-Connection: keep-alive\r\n\r\n").as_bytes()).await.unwrap();
    let r = read_all(&mut c).await;
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.ends_with("GET /a/b?q=1 HTTP/1.1"), "{r}");

    // upstream refuses the target: 502 and a recorded failure
    let mut c = at().await.unwrap();
    c.write_all(
        format!("CONNECT 127.0.0.1:9 HTTP/1.1\r\nProxy-Authorization: {auth}\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    assert!(read_all(&mut c).await.starts_with("HTTP/1.1 502"));
    assert_eq!(relay.exit_failure(), Some(RelayExitFailure::Unreachable));

    // close: the port stops answering
    relay.close();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(TcpStream::connect(("127.0.0.1", relay.port)).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_reports_wrong_socks_sign_in() {
    let (socks, target) = (socks_server("u", "p").await, target_server().await);
    let exit = Arc::new(SocksExit {
        host: "127.0.0.1".into(),
        port: socks,
        username: "u".into(),
        password: "wrong".into(),
    });
    let relay = Relay::open(exit).await.unwrap();
    let auth = {
        use base64::Engine;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", relay.username, relay.password))
        )
    };
    let mut c = TcpStream::connect(("127.0.0.1", relay.port)).await.unwrap();
    c.write_all(
        format!("CONNECT 127.0.0.1:{target} HTTP/1.1\r\nProxy-Authorization: {auth}\r\n\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    assert!(read_all(&mut c).await.starts_with("HTTP/1.1 502"));
    assert_eq!(relay.exit_failure(), Some(RelayExitFailure::SignIn));
}
