//! Tiny test HTTP proxy: answers plain GETs itself with its own name (proves which proxy a
//! profile used). Optional Basic auth: replies 407 until credentials match.
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

pub struct TestProxy {
    pub port: u16,
    pub hits: Arc<AtomicUsize>,
    pub auth_challenges: Arc<AtomicUsize>,
}

pub async fn start(name: &'static str, basic: Option<&'static str>) -> TestProxy {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let ch = Arc::new(AtomicUsize::new(0));
    let (h2, c2) = (hits.clone(), ch.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { break };
            let (h, c) = (h2.clone(), c2.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = s.read(&mut buf).await else { return };
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(creds) = basic {
                    use base64::Engine;
                    let want = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(creds));
                    if !req.lines().any(|l| l.to_lowercase().starts_with("proxy-authorization:") && l.contains(&want)) {
                        c.fetch_add(1, Ordering::Relaxed);
                        let _ = s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"spike\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                }
                h.fetch_add(1, Ordering::Relaxed);
                let body = format!("<!doctype html><title>via</title><h1 id=who>{name}</h1>");
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    TestProxy { port, hits, auth_challenges: ch }
}
