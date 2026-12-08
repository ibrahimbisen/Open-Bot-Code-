//! Launch Chrome with a profile dir, optional proxy, and read the DevTools port.
use crate::{Res, err};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::process::{Child, Command};

pub struct Launched {
    pub child: Child,
    pub ws_url: String,
    pub profile: PathBuf,
    pub spawn_to_ws_ms: u128,
}

#[derive(Default, Clone)]
pub struct LaunchOpts {
    pub proxy: Option<String>,
    pub headless: bool,
    pub extra: Vec<String>,
}

pub async fn launch(exe: &Path, profile: &Path, o: &LaunchOpts) -> Res<Launched> {
    std::fs::create_dir_all(profile)?;
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
    let mut args: Vec<String> = vec![
        "--remote-debugging-port=0".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
        "--window-size=1280,800".into(),
    ];
    if o.headless {
        args.push("--headless=new".into());
    }
    if let Some(p) = &o.proxy {
        args.push(format!("--proxy-server={p}"));
        args.push("--proxy-bypass-list=<-loopback>".into()); // proxy even localhost when asked
    }
    args.extend(o.extra.iter().cloned());
    args.push("about:blank".into());
    let t0 = Instant::now();
    let child = Command::new(exe)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let port_file = profile.join("DevToolsActivePort");
    for _ in 0..600 {
        if let Ok(s) = std::fs::read_to_string(&port_file) {
            let mut l = s.lines();
            if let (Some(port), Some(path)) = (l.next(), l.next()) {
                return Ok(Launched {
                    child,
                    ws_url: format!("ws://127.0.0.1:{port}{path}"),
                    profile: profile.into(),
                    spawn_to_ws_ms: t0.elapsed().as_millis(),
                });
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    err("DevToolsActivePort never appeared")
}

/// Total RSS in KiB of a process and all descendants (via ps; macOS and Linux).
pub async fn tree_rss_kib(root_pid: u32) -> u64 {
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,ppid=,rss="]).output().await else { return 0 };
    let text = String::from_utf8_lossy(&out.stdout);
    let rows: Vec<(u32, u32, u64)> = text
        .lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
        })
        .collect();
    let mut set = vec![root_pid];
    let mut total = 0;
    let mut i = 0;
    while i < set.len() {
        let pid = set[i];
        i += 1;
        for &(p, pp, rss) in &rows {
            if p == pid {
                total += rss;
            }
            if pp == pid && !set.contains(&p) {
                set.push(p);
            }
        }
    }
    total
}

/// Number of live processes whose command line mentions the profile dir (zombie/leak check).
pub async fn procs_for_profile(profile: &Path) -> usize {
    let Ok(out) = Command::new("ps").args(["-axo", "command="]).output().await else { return 0 };
    let needle = profile.display().to_string();
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.contains(&needle)).count()
}
