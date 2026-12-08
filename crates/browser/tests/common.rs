//! Shared helpers for browser tests: find Chrome, tiny static HTTP server, launch.
#![allow(dead_code)]
use codebot_browser::{
    download,
    launch::LaunchOpts,
    tab::{Browser, BrowserOpts, DialogPolicy},
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

pub fn chrome_root() -> PathBuf {
    let base: PathBuf = std::env::var("CB_BROWSER_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/Users/ibrahimbisen/CodeBot/browser-spike"));
    base.join("chrome")
}

pub fn chrome() -> Option<PathBuf> {
    download::find_chrome(&chrome_root())
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

pub fn file_url(name: &str) -> String {
    format!("file://{}/{name}.html", fixtures().display())
}

/// Serves the fixtures folder on 127.0.0.1. The task ends when the handle is aborted.
pub async fn serve() -> (u16, JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let h = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("/")
                    .trim_start_matches('/')
                    .to_string();
                let file = fixtures().join(if path.contains("..") {
                    "none".into()
                } else {
                    path
                });
                let (status, body) = match tokio::fs::read(&file).await {
                    Ok(b) => ("200 OK", b),
                    Err(_) => ("404 Not Found", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&body).await;
            });
        }
    });
    (port, h)
}

static N: AtomicU32 = AtomicU32::new(0);

pub fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "cb-browser-test-{}-{}-{tag}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub async fn launch(tag: &str, policy: DialogPolicy) -> (Browser, PathBuf) {
    let root = temp_dir(tag);
    let b = Browser::launch(BrowserOpts {
        exe: chrome().unwrap(),
        profile: root.join("profile"),
        launch: LaunchOpts::default(),
        download_dir: Some(root.join("dl")),
        dialog_policy: policy,
    })
    .await
    .unwrap();
    (b, root)
}
