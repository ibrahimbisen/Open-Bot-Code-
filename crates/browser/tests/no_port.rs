//! The agents' browser opens no TCP port: CDP runs over the DevTools pipe only (`pipe.rs`), so no other program on this
//! computer can reach its pages, cookies or downloads. The listening TCP sockets of every process of the browser are read
//! with the system's own tools (`lsof`, else `ss` on Linux; `netstat` on Windows) while the browser works (a page, a
//! screenshot, the live view). A browser started with the developer-tools port is the control: the same lookup finds its
//! port, so an empty answer means no port. Uses the pinned test Chrome only.
mod common;
use codebot_browser::{host::Host, tab::DialogPolicy};
use common::*;
use serde_json::{Value, json};
use std::{collections::HashSet, process::Command, time::Duration};

/// `(pid, parent pid)` of every process, or None without the tool.
fn processes() -> Option<Vec<(u32, u32)>> {
    let out = if cfg!(windows) {
        Command::new("powershell")
            .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId)\" }"])
            .output()
            .ok()?
    } else {
        Command::new("ps").args(["-axo", "pid=,ppid="]).output().ok()?
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    Some(
        text.lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace().map(|v| v.parse::<u32>());
                Some((f.next()?.ok()?, f.next()?.ok()?))
            })
            .collect(),
    )
}

/// `leader` and every process below it.
fn tree(leader: u32) -> HashSet<u32> {
    let all = processes().unwrap_or_default();
    let mut found = HashSet::from([leader]);
    loop {
        let before = found.len();
        for (pid, parent) in &all {
            if found.contains(parent) {
                found.insert(*pid);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Process ids that hold a listening TCP socket (IPv4 or IPv6), or None when no tool could tell.
fn listening_pids() -> Option<HashSet<u32>> {
    let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
    if cfg!(windows) {
        let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut v6 = Command::new("netstat").args(["-ano", "-p", "TCPv6"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        v6.push_str(&text);
        return Some(v6.lines().filter(|l| l.contains("LISTENING")).filter_map(|l| l.split_whitespace().last().and_then(digits)).collect());
    }
    if let Ok(out) = Command::new("lsof").args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fp"]).output() {
        // Exit 1 with no output: no listening socket of this user at all.
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        return Some(text.lines().filter_map(|l| l.strip_prefix('p')).filter_map(digits).collect());
    }
    let out = Command::new("ss").args(["-ltnpH"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    Some(text.split("pid=").skip(1).filter_map(digits).collect())
}

/// The listening sockets that belong to the browser whose main process is `pid`.
fn browser_listeners(pid: u32) -> Option<Vec<u32>> {
    let ours = tree(pid);
    assert!(ours.contains(&pid));
    let mut hit: Vec<u32> = listening_pids()?.intersection(&ours).copied().collect();
    hit.sort_unstable();
    Some(hit)
}

async fn next_event(rx: &mut tokio::sync::mpsc::Receiver<Value>, kind: &str, ms: u64) -> Option<Value> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(v)) if v["payload"]["kind"] == kind => return Some(v["payload"].clone()),
            Ok(Some(_)) => {}
            _ => return None,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_listening_port_belongs_to_the_agents_browser() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    if listening_pids().is_none() {
        eprintln!("SKIP: no lsof, ss or netstat to list listening sockets");
        return;
    }
    let (port, _server) = serve().await;

    // Control: the developer-tools port is found by the same lookup.
    let (dev, dev_root) = launch_with_port("no-port-control", DialogPolicy::Dismiss).await;
    let dev_pid = dev.pid().expect("pid");
    let dev_listeners = browser_listeners(dev_pid).unwrap();
    assert!(!dev_listeners.is_empty(), "the lookup must find the port of a browser that has one");
    assert!(dev.cdp_ws_url().is_some_and(|u| u.starts_with("ws://127.0.0.1:")));
    dev.close().await;
    let _ = std::fs::remove_dir_all(dev_root);

    // The agents' browser, started by the host as the app starts it.
    let root = temp_dir("no-port");
    let (tx, mut rx) = tokio::sync::mpsc::channel(512);
    let host = Host::new(tx);
    let profile = root.join("profile");
    host.handle("launch", json!({"profile": profile, "chromeRoot": chrome_root(), "downloadDir": root.join("dl"), "lazy": true}))
        .await
        .unwrap();
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    let started = next_event(&mut rx, "browser.started", 10_000).await.expect("browser.started");
    let pid = started["pid"].as_u64().expect("pid") as u32;
    let id = tab["tabId"].clone();
    host.handle("navigate", json!({"tabId": id, "url": format!("http://127.0.0.1:{port}/01-form.html"), "waitUntil": "load"}))
        .await
        .unwrap();
    // The features that used the port before all work over the pipe: a page, its snapshot, a screenshot, the live view.
    let snapshot = host.handle("snapshot", json!({"tabId": id})).await.unwrap();
    assert!(snapshot.to_string().contains("textbox") || snapshot.to_string().contains("button"), "{snapshot}");
    let shot = host.handle("screenshot", json!({"tabId": id, "format": "png"})).await.unwrap();
    assert!(shot["data"].as_str().is_some_and(|d| d.starts_with("iVBOR")), "{shot}");
    host.handle("screencastStart", json!({"tabId": id})).await.unwrap();
    host.handle("navigate", json!({"tabId": id, "url": format!("http://127.0.0.1:{port}/anim.html"), "waitUntil": "load"}))
        .await
        .unwrap();
    assert!(next_event(&mut rx, "screencast.frame", 10_000).await.is_some(), "the live view gets frames");

    assert_eq!(browser_listeners(pid).unwrap(), Vec::<u32>::new(), "a process of the agents' browser listens on TCP");
    assert!(!profile.join("DevToolsActivePort").exists(), "no DevTools port was opened");
    let mut seen = tree(pid);
    seen.remove(&pid);
    assert!(!seen.is_empty(), "the browser's helper processes were looked at too");

    host.handle("screencastStop", json!({"tabId": id})).await.unwrap();
    host.handle("close", json!({})).await.unwrap();
    let _ = std::fs::remove_dir_all(root);
}
