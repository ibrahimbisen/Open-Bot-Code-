//! Sunshine + Moonlight Web launcher (src/main/sunshine-moonlight-runtime.ts): ports, config files, supervision.
//! Real Sunshine is never needed to test this: programs and readiness checks are injected (`Spawner`, `Readiness`).
//!
//! Left in TypeScript for now (TODO): Moonlight bootstrap/pairing HTTP calls and the Sunshine REST client over pinned TLS
//! (`bootstrapMoonlight`, `sunshineJson`), display listing, and the new uncommitted features named in lib.rs.

use crate::lock::RuntimePaths;
use crate::process::{ProcEvent, SpawnSpec, Spawner, Supervised};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub const SUNSHINE_DEFAULT_BASE_PORT: u32 = 47_989;
pub const PORT_FAMILY_OFFSETS: [i32; 7] = [-5, 0, 1, 9, 10, 11, 21];
const FAMILY_MIN_OFFSET: i32 = -5;
const FAMILY_MAX_OFFSET: i32 = 21;
const FAMILY_SPAN: u32 = (FAMILY_MAX_OFFSET - FAMILY_MIN_OFFSET + 1) as u32;
pub const BASE_PORT_STEP: u32 = FAMILY_SPAN + 5;
pub const BASE_PORT_CEILING: u32 = 65_535 - FAMILY_MAX_OFFSET as u32;
pub const ALLOCATION_ATTEMPTS: u32 = 64;
pub const START_ATTEMPTS: u32 = 3;
pub const WEBRTC_RANGE_SIZE: u32 = 32;
pub const WEBRTC_RANGE_START: u32 = 40_000;
pub const SCREEN_CAPTURE_DENIED: &str = "No screen capture permission";
pub const WINDOWS_CAPTURE_DENIED: &str = "DuplicateOutput() test failed [0x80070005]";

#[derive(Debug, Error)]
pub enum RemoteError {
    #[error("no free Sunshine ports")]
    SunshinePortsUnavailable,
    #[error("no free Moonlight ports")]
    MoonlightPortsUnavailable,
    #[error("{stage} did not start: {reason}")]
    Start { stage: &'static str, reason: String },
    #[error("macOS screen recording is not allowed for Sunshine")]
    ScreenCaptureDenied,
    #[error("Windows refused screen capture to Sunshine")]
    WindowsCaptureDenied,
    #[error("io: {0}")]
    Io(String),
}

impl From<std::io::Error> for RemoteError {
    fn from(e: std::io::Error) -> Self {
        RemoteError::Io(e.to_string())
    }
}

/// `createOutputPhraseWatcher`: finds a phrase split across chunks.
pub struct PhraseWatcher {
    phrase: String,
    printed: String,
}

impl PhraseWatcher {
    pub fn new(phrase: &str) -> Self {
        Self { phrase: phrase.to_string(), printed: String::new() }
    }
    pub fn feed(&mut self, message: &str) -> bool {
        self.printed.push_str(message);
        let said = self.printed.contains(&self.phrase);
        // Keep the last `phrase.len()` UTF-16 units in TS; bytes here, cut on a char boundary.
        let keep = self.phrase.len();
        if self.printed.len() > keep {
            let mut cut = self.printed.len() - keep;
            while !self.printed.is_char_boundary(cut) {
                cut += 1;
            }
            self.printed.drain(..cut);
        }
        said
    }
}

pub fn http_port(base: u32) -> u32 {
    base
}
pub fn https_port(base: u32) -> u32 {
    base + 1
}
pub fn port_family(base: u32) -> (i64, i64) {
    (base as i64 + FAMILY_MIN_OFFSET as i64, base as i64 + FAMILY_MAX_OFFSET as i64)
}
pub fn families_overlap(a: u32, b: u32) -> bool {
    let (a0, a1) = port_family(a);
    let (b0, b1) = port_family(b);
    a0 <= b1 && b0 <= a1
}

/// `sunshinePasswordHash`: sha256(password + salt), bytes reversed, upper-case hex.
pub fn password_hash(password: &str, salt: &str) -> String {
    let mut digest: Vec<u8> = Sha256::digest(format!("{password}{salt}").as_bytes()).to_vec();
    digest.reverse();
    digest.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn moonlight_slot_user(slot: u32) -> String {
    format!("codebot-remote-slot-{slot}")
}

/// Base ports claimed by running runtimes in this process (TS `claimedSunshineBasePorts`).
fn claimed() -> &'static Mutex<BTreeSet<u32>> {
    static CLAIMED: OnceLock<Mutex<BTreeSet<u32>>> = OnceLock::new();
    CLAIMED.get_or_init(Default::default)
}

pub fn release_base_port(base: u32) {
    claimed().lock().unwrap().remove(&base);
}

async fn tcp_free(port: u32) -> Option<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(("127.0.0.1", u16::try_from(port).ok()?)).await.ok()
}

fn udp_free(port: u32) -> Option<std::net::UdpSocket> {
    std::net::UdpSocket::bind(("127.0.0.1", u16::try_from(port).ok()?)).ok()
}

/// TCP and UDP free on every port of the family (sockets are held while checking, released after).
pub async fn family_free(base: u32) -> bool {
    let mut held = vec![];
    for offset in PORT_FAMILY_OFFSETS {
        let Ok(port) = u32::try_from(base as i64 + offset as i64) else { return false };
        let Some(tcp) = tcp_free(port).await else { return false };
        let Some(udp) = udp_free(port) else { return false };
        held.push((tcp, udp));
    }
    true
}

/// `allocateSunshineBasePort`: first base port whose whole family is free and not claimed here. Claim it; caller releases.
pub async fn allocate_base_port() -> Result<u32, RemoteError> {
    let mut candidate = SUNSHINE_DEFAULT_BASE_PORT;
    for _ in 0..ALLOCATION_ATTEMPTS {
        if candidate > BASE_PORT_CEILING {
            break;
        }
        let port = candidate;
        let taken = {
            let mut set = claimed().lock().unwrap();
            if set.iter().any(|&active| families_overlap(port, active)) {
                true
            } else {
                set.insert(port);
                false
            }
        };
        if !taken {
            if family_free(port).await {
                return Ok(port);
            }
            release_base_port(port);
        }
        candidate += BASE_PORT_STEP;
    }
    Err(RemoteError::SunshinePortsUnavailable)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PortRange {
    pub min: u32,
    pub max: u32,
}

/// `allocateWebRtcPortRange`: TCP on `min` free and UDP free over the whole range. No claim set: the caller keeps the range.
pub async fn allocate_webrtc_range(skip: &[PortRange]) -> Result<PortRange, RemoteError> {
    let mut min = WEBRTC_RANGE_START;
    while min + WEBRTC_RANGE_SIZE - 1 <= 65_535 {
        let range = PortRange { min, max: min + WEBRTC_RANGE_SIZE - 1 };
        if !skip.iter().any(|s| s.min == range.min) && tcp_free(min).await.is_some() {
            let socks: Vec<_> = (range.min..=range.max).map(udp_free).collect();
            if socks.iter().all(Option::is_some) {
                return Ok(range);
            }
        }
        min += WEBRTC_RANGE_SIZE;
    }
    Err(RemoteError::MoonlightPortsUnavailable)
}

pub struct SunshineConf<'a> {
    pub state_dir: &'a str,
    pub platform: &'a str,
    pub base_port: u32,
    pub selected_display_id: Option<&'a str>,
    pub software_encoder: bool,
}

/// Text of `sunshine.conf`, line for line like `writeSunshineConfig`. `state_dir` is already the short path on Windows.
pub fn sunshine_conf(c: &SunshineConf) -> String {
    let join = |name: &str| Path::new(c.state_dir).join(name).to_string_lossy().into_owned();
    let mut v = vec![
        "sunshine_name = CodeBot Remote Desktop".to_string(),
        format!("port = {}", c.base_port),
        "upnp = disabled".into(),
        "stream_audio = enabled".into(),
        "origin_web_ui_allowed = pc".into(),
        "address_family = ipv4".into(),
        "bind_address = 127.0.0.1".into(),
        format!("credentials_file = {}", join("sunshine-credentials.json")),
        format!("file_state = {}", join("sunshine-state.json")),
        format!("file_apps = {}", join("sunshine-apps.json")),
        format!("pkey = {}", join("sunshine-key.pem")),
        format!("cert = {}", join("sunshine-cert.pem")),
        format!("log_path = {}", join("sunshine.log")),
    ];
    if let Some(id) = c.selected_display_id {
        v.push(format!("output_name = {id}"));
    }
    if c.platform == "linux" {
        v.push("capture = x11".into());
        v.push("encoder = software".into());
    }
    if c.platform == "darwin" {
        v.push("system_tray = disabled".into());
    }
    if c.software_encoder {
        v.push("encoder = software".into());
    }
    format!("{}\n", v.join("\n"))
}

pub fn sunshine_apps_json() -> String {
    format!("{}\n", serde_json::to_string_pretty(&json!({ "env": {}, "apps": [{ "name": "Desktop", "image_path": "desktop.png" }] })).unwrap())
}

pub struct MoonlightConf<'a> {
    pub state_dir: &'a str,
    pub platform: &'a str,
    pub moonlight_port: u32,
    pub webrtc: PortRange,
    pub header: &'a str,
    pub sunshine_http_port: u32,
    pub pairing_name: &'a str,
    pub streamer_path: &'a str,
}

pub fn ice_helper_name(platform: &str) -> &'static str {
    if platform == "win32" { "codebot-ice-helper.cmd" } else { "codebot-ice-helper.sh" }
}

pub fn ice_helper_contents(platform: &str) -> String {
    if platform == "win32" {
        "@powershell.exe -NoProfile -NonInteractive -Command \"(Invoke-WebRequest -UseBasicParsing -Headers @{Authorization=('Bearer ' + $env:CODEBOT_ICE_HELPER_TOKEN)} -Uri $env:CODEBOT_ICE_HELPER_URL).Content\"\r\n".to_string()
    } else {
        "#!/bin/sh\nprintf 'header = \"Authorization: Bearer %s\"\\nurl = \"%s\"\\n' \"$CODEBOT_ICE_HELPER_TOKEN\" \"$CODEBOT_ICE_HELPER_URL\" | /usr/bin/curl --fail --silent --show-error --config -\n".to_string()
    }
}

/// `moonlight-config.json` (pretty, 2 spaces, trailing newline).
pub fn moonlight_config(c: &MoonlightConf) -> String {
    let join = |name: &str| Path::new(c.state_dir).join(name).to_string_lossy().into_owned();
    let config = json!({
        "data_storage": { "type": "json", "path": join("moonlight-data.json"), "session_expiration_check_interval": { "secs": 300, "nanos": 0 } },
        "webrtc": {
            "ice_servers": [],
            "ice_server_script": join(ice_helper_name(c.platform)),
            "port_range": { "min": c.webrtc.min, "max": c.webrtc.max },
            "nat_1to1": null,
            "network_types": ["udp4", "udp6", "tcp4", "tcp6"],
            "include_loopback_candidates": false
        },
        "web_server": {
            "bind_address": format!("127.0.0.1:{}", c.moonlight_port),
            "certificate": null,
            "url_path_prefix": "",
            "session_cookie_secure": false,
            "forwarded_header": { "username_header": c.header, "auto_create_missing_user": true },
            "first_login_create_admin": false,
            "first_login_assign_global_hosts": true,
            "default_user_id": null,
            "default_role_id": null,
            "session_cookie_expiration": { "secs": 3600, "nanos": 0 }
        },
        "moonlight": { "default_http_port": c.sunshine_http_port, "pair_device_name": c.pairing_name },
        "streamer_path": c.streamer_path,
        "log": { "level_filter": "Info", "file_path": join("moonlight.log"), "dev_venator": false },
        "default_settings": null
    });
    format!("{}\n", serde_json::to_string_pretty(&config).unwrap())
}

pub fn moonlight_args(state_dir: &str, port: u32, streamer: &str) -> Vec<String> {
    vec![
        "--config-path".into(),
        Path::new(state_dir).join("moonlight-config.json").to_string_lossy().into_owned(),
        "--bind-address".into(),
        format!("127.0.0.1:{port}"),
        "--streamer-path".into(),
        streamer.into(),
        "run".into(),
    ]
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// What the launcher waits on before it calls a process "up": `ready(port)`. Real Sunshine answers HTTPS with a pinned
/// certificate (`api::sunshine_ready`); `tcp_ready` only checks that the TCP port accepts (tests).
pub type ReadyFn = Arc<dyn Fn(u32) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

pub fn tcp_ready() -> ReadyFn {
    Arc::new(|port| {
        Box::pin(async move {
            match u16::try_from(port) {
                Ok(p) => tokio::net::TcpStream::connect(("127.0.0.1", p)).await.is_ok(),
                Err(_) => false,
            }
        })
    })
}

pub struct LaunchOptions {
    pub paths: RuntimePaths,
    pub state_dir: PathBuf,
    pub platform: String,
    pub username: String,
    pub password: String,
    pub header: String,
    pub pairing_name: String,
    pub ice_token: String,
    pub ice_endpoint: String,
    pub selected_display_id: Option<String>,
    /// Extra environment for children (the TS passes the agent display environment).
    pub extra_env: HashMap<String, String>,
    /// The caller found the 7-day software-encoder marker (Windows only, TS `softwareEncoderActive`).
    pub software_encoder: bool,
    pub ready_timeout: Duration,
    pub poll: Duration,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub sunshine_base_port: u32,
    pub moonlight_port: u32,
    pub webrtc: PortRange,
}

pub struct Launcher {
    opts: LaunchOptions,
    spawner: Arc<dyn Spawner>,
    ready: ReadyFn,
    moonlight_ready: Option<ReadyFn>,
    events: mpsc::Sender<ProcEvent>,
    sunshine: Option<Supervised>,
    moonlight: Option<Supervised>,
    running: Option<Running>,
    flags: Arc<Flags>,
    pumps: JoinSet<()>,
}

#[derive(Default)]
struct Flags {
    screen: AtomicBool,
    windows: AtomicBool,
}

impl Launcher {
    pub fn new(opts: LaunchOptions, spawner: Arc<dyn Spawner>, ready: ReadyFn, events: mpsc::Sender<ProcEvent>) -> Self {
        Self { opts, spawner, ready, moonlight_ready: None, events, sunshine: None, moonlight: None, running: None, flags: Arc::default(), pumps: JoinSet::new() }
    }

    /// Use another readiness check for Moonlight Web (default: the same as Sunshine's).
    pub fn with_moonlight_ready(mut self, ready: ReadyFn) -> Self {
        self.moonlight_ready = Some(ready);
        self
    }

    pub fn running(&self) -> Option<&Running> {
        self.running.as_ref()
    }

    pub fn screen_capture_denied(&self) -> bool {
        self.flags.screen.load(Ordering::SeqCst)
    }

    /// The state directory as Sunshine and Moonlight see it (8.3 form on Windows when the real one is not ASCII).
    fn state_dir(&self) -> String {
        crate::short_path::short_path(&self.opts.state_dir.to_string_lossy())
    }

    fn write_sunshine_files(&self, base: u32) -> Result<(), RemoteError> {
        let dir = self.state_dir();
        let conf = sunshine_conf(&SunshineConf {
            state_dir: &dir,
            platform: &self.opts.platform,
            base_port: base,
            selected_display_id: self.opts.selected_display_id.as_deref(),
            software_encoder: self.opts.software_encoder && self.opts.platform == "win32",
        });
        write_private(&self.opts.state_dir.join("sunshine.conf"), &conf)?;
        write_private(&self.opts.state_dir.join("sunshine-apps.json"), &sunshine_apps_json())?;
        Ok(())
    }

    fn write_credentials(&self) -> Result<(), RemoteError> {
        use rand::RngCore;
        let mut raw = [0u8; 16];
        rand::rng().fill_bytes(&mut raw);
        let salt: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let body = json!({ "username": self.opts.username, "salt": salt, "password": password_hash(&self.opts.password, &salt) });
        write_private(&self.opts.state_dir.join("sunshine-credentials.json"), &body.to_string())?;
        Ok(())
    }

    /// Pump a child's events to the caller: redact the Moonlight header, and for Sunshine watch for the capture-denied phrases.
    fn pump(&mut self, sunshine: bool) -> mpsc::Sender<ProcEvent> {
        let (tx, mut rx) = mpsc::channel::<ProcEvent>(256);
        let out = self.events.clone();
        let header = self.opts.header.clone();
        let flags = self.flags.clone();
        self.pumps.spawn(async move {
            let mut screen = PhraseWatcher::new(SCREEN_CAPTURE_DENIED);
            let mut windows = PhraseWatcher::new(WINDOWS_CAPTURE_DENIED);
            while let Some(event) = rx.recv().await {
                let event = match event {
                    ProcEvent::Output { name, line } => {
                        if sunshine {
                            if screen.feed(&line) {
                                flags.screen.store(true, Ordering::SeqCst);
                            }
                            if windows.feed(&line) {
                                flags.windows.store(true, Ordering::SeqCst);
                            }
                        }
                        ProcEvent::Output { name, line: line.replace(&header, "[REDACTED]") }
                    }
                    other => other,
                };
                if out.send(event).await.is_err() {
                    break;
                }
            }
        });
        tx
    }

    async fn wait_ready(&mut self, name: &'static str, port: u32, is_sunshine: bool) -> Result<(), RemoteError> {
        let deadline = tokio::time::Instant::now() + self.opts.ready_timeout;
        loop {
            if self.flags.windows.load(Ordering::SeqCst) {
                return Err(RemoteError::WindowsCaptureDenied);
            }
            let proc = if is_sunshine { self.sunshine.as_ref() } else { self.moonlight.as_ref() };
            if proc.is_some_and(|p| p.exit().is_some()) {
                return Err(RemoteError::Start { stage: name, reason: format!("{name} exited before it answered on port {port}") });
            }
            let check = if is_sunshine { &self.ready } else { self.moonlight_ready.as_ref().unwrap_or(&self.ready) };
            if check(port).await {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(RemoteError::Start { stage: name, reason: format!("{name} did not answer on port {port} in time") });
            }
            tokio::time::sleep(self.opts.poll).await;
        }
    }

    /// Write the Sunshine files, start the process and wait until it answers (`startSunshineOnce`).
    async fn launch_sunshine(&mut self, base: u32) -> Result<(), RemoteError> {
        self.write_sunshine_files(base)?;
        let tx = self.pump(true);
        let sunshine_program = crate::short_path::short_path(&self.opts.paths.sunshine);
        let conf = Path::new(&self.state_dir()).join("sunshine.conf").to_string_lossy().into_owned();
        let spec = self.spawn_spec(&sunshine_program, vec![conf], &[("CODEBOT_REMOTE_SETUP", "1")]);
        self.flags.screen.store(false, Ordering::SeqCst);
        self.flags.windows.store(false, Ordering::SeqCst);
        self.sunshine = Some(Supervised::start("sunshine", &*self.spawner, &spec, tx).map_err(|e| RemoteError::Start { stage: "sunshine", reason: e.to_string() })?);
        self.wait_ready("sunshine", https_port(base), true).await
    }

    /// `selectDisplay` while running: rewrite the config for the new display, stop Sunshine and start it once more on the
    /// same ports (no retry, like TS).
    pub async fn restart_sunshine(&mut self, display_id: Option<String>) -> Result<(), RemoteError> {
        let Some(base) = self.running.as_ref().map(|r| r.sunshine_base_port) else {
            return Err(RemoteError::Start { stage: "sunshine", reason: "the remote desktop runtime is not running".into() });
        };
        self.opts.selected_display_id = display_id;
        self.write_sunshine_files(base)?;
        if let Some(s) = self.sunshine.take() {
            s.stop(Duration::from_secs(3)).await;
        }
        self.launch_sunshine(base).await
    }

    /// Windows: Sunshine was denied the screen (needs a new start with the desktop unlocked).
    pub fn windows_capture_denied(&self) -> bool {
        self.flags.windows.load(Ordering::SeqCst)
    }

    fn spawn_spec(&self, program: &str, args: Vec<String>, extra: &[(&str, &str)]) -> SpawnSpec {
        let mut env = self.opts.extra_env.clone();
        for (k, v) in extra {
            env.insert((*k).to_string(), (*v).to_string());
        }
        SpawnSpec { program: PathBuf::from(program), args, cwd: Path::new(program).parent().map(Path::to_path_buf), env, pipe_stdin: false }
    }

    /// Start Sunshine (up to three attempts, new ports each time), then Moonlight Web. Stops everything on failure.
    pub async fn start(&mut self) -> Result<Running, RemoteError> {
        let result = self.start_inner().await;
        if result.is_err() {
            self.stop(Duration::from_secs(2)).await;
        }
        result
    }

    async fn start_inner(&mut self) -> Result<Running, RemoteError> {
        std::fs::create_dir_all(&self.opts.state_dir)?;
        let mut base = allocate_base_port().await?;
        let webrtc = allocate_webrtc_range(&[]).await?;
        let moonlight_port = {
            let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            l.local_addr()?.port() as u32
        };
        self.write_credentials()?;
        let mut last = String::new();
        let mut started = false;
        for attempt in 0..START_ATTEMPTS {
            match self.launch_sunshine(base).await {
                Ok(()) => {
                    started = true;
                    break;
                }
                Err(error) => {
                    last = error.to_string();
                    if let Some(s) = self.sunshine.take() {
                        s.stop(Duration::from_secs(2)).await;
                    }
                    if attempt + 1 >= START_ATTEMPTS || self.flags.windows.load(Ordering::SeqCst) {
                        if self.flags.windows.load(Ordering::SeqCst) {
                            release_base_port(base);
                            return Err(RemoteError::WindowsCaptureDenied);
                        }
                        break;
                    }
                    release_base_port(base);
                    base = allocate_base_port().await?;
                }
            }
        }
        if !started {
            release_base_port(base);
            if self.flags.screen.load(Ordering::SeqCst) {
                return Err(RemoteError::ScreenCaptureDenied);
            }
            return Err(RemoteError::Start { stage: "sunshine", reason: last });
        }
        let dir = self.state_dir();
        write_private(
            &self.opts.state_dir.join("moonlight-config.json"),
            &moonlight_config(&MoonlightConf {
                state_dir: &dir,
                platform: &self.opts.platform,
                moonlight_port,
                webrtc,
                header: &self.opts.header,
                sunshine_http_port: http_port(base),
                pairing_name: &self.opts.pairing_name,
                streamer_path: &self.opts.paths.moonlight_streamer,
            }),
        )?;
        let helper = self.opts.state_dir.join(ice_helper_name(&self.opts.platform));
        std::fs::write(&helper, ice_helper_contents(&self.opts.platform))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        }
        let tx = self.pump(false);
        let program = self.opts.paths.moonlight_web_server.clone();
        let args = moonlight_args(&dir, moonlight_port, &self.opts.paths.moonlight_streamer);
        let (endpoint, token) = (self.opts.ice_endpoint.clone(), self.opts.ice_token.clone());
        let spec = self.spawn_spec(&program, args, &[("CODEBOT_ICE_HELPER_URL", &endpoint), ("CODEBOT_ICE_HELPER_TOKEN", &token)]);
        self.moonlight = Some(Supervised::start("moonlight", &*self.spawner, &spec, tx).map_err(|e| RemoteError::Start { stage: "moonlight", reason: e.to_string() })?);
        self.wait_ready("moonlight", moonlight_port, false).await?;
        let running = Running { sunshine_base_port: base, moonlight_port, webrtc };
        self.running = Some(running.clone());
        Ok(running)
    }

    /// Reverse order: Moonlight first, then Sunshine. Releases the claimed port.
    pub async fn stop(&mut self, grace: Duration) {
        if let Some(m) = self.moonlight.take() {
            m.stop(grace).await;
        }
        if let Some(s) = self.sunshine.take() {
            s.stop(grace).await;
        }
        if let Some(r) = self.running.take() {
            release_base_port(r.sunshine_base_port);
        }
        // Senders are gone with the children; the pumps end by themselves. Abort stragglers.
        let _ = tokio::time::timeout(grace, async { while self.pumps.join_next().await.is_some() {} }).await;
        self.pumps.abort_all();
    }

    /// True when one of the children ended by itself (the caller then tears the runtime down).
    pub fn child_ended(&self) -> Option<&'static str> {
        if self.sunshine.as_ref().is_some_and(|p| p.exit().is_some()) {
            return Some("sunshine");
        }
        if self.moonlight.as_ref().is_some_and(|p| p.exit().is_some()) {
            return Some("moonlight");
        }
        None
    }
}
