//! Launch Chrome with a profile dir and optional proxy, read the DevTools port, and stop the whole
//! process tree. Profiles passed in by callers; this module never picks a profile location.
use crate::{Res, err};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::process::{Child, Command};

#[derive(Clone, Debug)]
pub struct LaunchOpts {
    /// `http://host:port` or `socks5://host:port`.
    pub proxy: Option<String>,
    /// Also send localhost through the proxy (tests only).
    pub proxy_loopback: bool,
    pub headless: bool,
    pub window: (u32, u32),
    pub extra: Vec<String>,
}

impl Default for LaunchOpts {
    fn default() -> Self {
        Self {
            proxy: None,
            proxy_loopback: false,
            headless: true,
            window: (1280, 800),
            extra: vec![],
        }
    }
}

pub struct Launched {
    pub child: Child,
    pub ws_url: String,
    pub profile: PathBuf,
    pub spawn_to_ws_ms: u128,
}

pub fn chrome_args(profile: &Path, o: &LaunchOpts) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--remote-debugging-port=0".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--disable-sync".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
        format!("--window-size={},{}", o.window.0, o.window.1),
    ];
    if o.headless {
        args.push("--headless=new".into());
    }
    if let Some(p) = &o.proxy {
        args.push(format!("--proxy-server={p}"));
        if o.proxy_loopback {
            args.push("--proxy-bypass-list=<-loopback>".into());
        }
    }
    args.extend(o.extra.iter().cloned());
    args.push("about:blank".into());
    args
}

pub async fn launch(exe: &Path, profile: &Path, o: &LaunchOpts) -> Res<Launched> {
    std::fs::create_dir_all(profile)?;
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
    let t0 = Instant::now();
    let mut cmd = Command::new(exe);
    cmd.args(chrome_args(profile, o))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0); // own group so the whole tree can be killed
    let mut child = cmd.spawn()?;
    let port_file = profile.join("DevToolsActivePort");
    for _ in 0..800 {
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
        if let Ok(Some(status)) = child.try_wait() {
            return err(format!("browser exited during start: {status}"));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    kill_tree(&mut child).await;
    err("DevToolsActivePort never appeared")
}

/// Kill the browser and all its children (own process group on unix, `taskkill /T` on Windows).
pub async fn kill_tree(child: &mut Child) {
    if let Some(pid) = child.id() {
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
    let _ = child.kill().await;
}

/// Number of live processes whose command line mentions the profile dir (leak check, unix only).
pub async fn procs_for_profile(profile: &Path) -> usize {
    let Ok(out) = Command::new("ps").args(["-axo", "command="]).output().await else {
        return 0;
    };
    let needle = profile.display().to_string();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(&needle))
        .count()
}
