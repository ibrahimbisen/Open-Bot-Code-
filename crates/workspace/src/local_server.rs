//! Leaf parts of the local (this computer) team servers, from src/main/local-servers/* and
//! src/main/local-server-child.ts: the registry file, the child process protocol (ready line, control
//! pipe, stop with grace), the restart rule and port helpers.
//!
//! Not ported here: account publishing, token pinning and the member/marketplace relays. They need the
//! central-auth code and stay in TypeScript until that part moves.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::task::JoinHandle;

pub const LOCAL_SERVERS_FILE: &str = "codebot-local-servers-v1.json";
pub const LOCAL_SERVER_LIMIT: usize = 5;
pub const READY_PREFIX: &str = "CODEBOT_LOCAL_SERVER_READY ";
pub const WORKING_PREFIX: &str = "CODEBOT_LOCAL_SERVER_WORKING ";
pub const MEMBERS_REQUEST: &str = "CODEBOT_LOCAL_SERVER_REQUEST members";
pub const OWNER_USERNAME: &str = "owner";
pub const READY_TIMEOUT: Duration = Duration::from_secs(90);
pub const STOP_GRACE: Duration = Duration::from_millis(6_000);
pub const RESTART_DELAY: Duration = Duration::from_secs(5);
pub const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const RESTART_LIMIT: usize = 3;

pub mod env {
    pub const CHILD: &str = "CODEBOT_LOCAL_SERVER_CHILD";
    pub const AGENT_ROOT: &str = "CODEBOT_LOCAL_SERVER_ROOT";
    pub const NAME: &str = "CODEBOT_LOCAL_SERVER_NAME";
    pub const SECRET: &str = "CODEBOT_LOCAL_SERVER_SECRET";
    pub const RUNTIME_ROOT: &str = "CODEBOT_LOCAL_SERVER_RUNTIMES";
}

// ---------- ready line ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ready {
    #[serde(rename = "serverId")]
    pub server_id: String,
    #[serde(rename = "serverName")]
    pub server_name: String,
    #[serde(rename = "apiUrl")]
    pub api_url: String,
    pub fingerprint: String,
    #[serde(rename = "publicKey")]
    pub public_key: String,
    #[serde(rename = "ownerMemberId")]
    pub owner_member_id: String,
}

/// `isLocalDevelopmentApi`: http on localhost or 127.0.0.1.
pub fn is_local_development_api(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1"
}

/// The JSON after a line prefix, read like `JSON.parse` (the child writes it with `JSON.stringify`, which keeps a lone
/// UTF-16 surrogate as an escape; it is read as U+FFFD).
fn json_after(line: &str, prefix: &str) -> Option<Value> {
    codebot_bridge::line_json::parse_value(line.strip_prefix(prefix)?.as_bytes()).ok()
}

pub fn parse_ready_line(line: &str) -> Option<Ready> {
    let ready: Ready = serde_json::from_value(json_after(line, READY_PREFIX)?).ok()?;
    is_local_development_api(&ready.api_url).then_some(ready)
}

pub fn parse_working_line(line: &str) -> Option<Vec<Value>> {
    match json_after(line, WORKING_PREFIX)? {
        Value::Array(items) => Some(items),
        _ => None,
    }
}

/// The port of the API URL (80 when none).
pub fn api_port(api_url: &str) -> Option<u16> {
    let rest = api_url.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    match authority.rsplit_once(':') {
        Some((_, port)) => port.parse().ok(),
        None => Some(80),
    }
}

/// Asks the OS for a free loopback port (bind to 0, read it, release it).
pub async fn find_free_port() -> std::io::Result<u16> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    Ok(listener.local_addr()?.port())
}

/// True when something accepts connections on the loopback port.
pub async fn port_is_open(port: u16, timeout: Duration) -> bool {
    matches!(tokio::time::timeout(timeout, tokio::net::TcpStream::connect(("127.0.0.1", port))).await, Ok(Ok(_)))
}

// ---------- restart rule ----------

/// Three restarts in ten minutes; a fourth exit inside the window stops restarting.
#[derive(Default)]
pub struct RestartTracker {
    exits: HashMap<String, Vec<Instant>>,
}

impl RestartTracker {
    /// Records an unexpected exit. Returns the delay before the restart, or `None` when the limit is reached.
    pub fn on_exit(&mut self, id: &str, now: Instant) -> Option<Duration> {
        let exits = self.exits.entry(id.to_owned()).or_default();
        exits.retain(|t| now.duration_since(*t) < RESTART_WINDOW);
        exits.push(now);
        (exits.len() <= RESTART_LIMIT).then_some(RESTART_DELAY)
    }
    pub fn forget(&mut self, id: &str) {
        self.exits.remove(id);
    }
}

// ---------- registry file ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredLocalServer {
    pub id: String,
    pub name: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "encryptedSecret")]
    pub encrypted_secret: String,
    #[serde(rename = "serverId")]
    pub server_id: Option<String>,
    pub fingerprint: Option<String>,
    #[serde(rename = "publicKey")]
    pub public_key: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    servers: Vec<StoredLocalServer>,
    #[serde(rename = "removedHostIds", default, skip_serializing_if = "Vec::is_empty")]
    removed_host_ids: Vec<String>,
}

fn is_folder_id(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(g, n)| g.len() == n && g.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)))
}

#[derive(Debug)]
pub enum RegistryError {
    Io(std::io::Error),
    Unreadable(String),
    ReadOnly,
    Limit(usize),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::Io(e) => write!(f, "{e}"),
            RegistryError::Unreadable(path) => write!(f, "The file {path} cannot be read."),
            RegistryError::ReadOnly => write!(f, "The list of servers on this computer could not be read, so it cannot be changed."),
            RegistryError::Limit(n) => write!(f, "You can run at most {n} servers on this computer."),
        }
    }
}

impl From<std::io::Error> for RegistryError {
    fn from(error: std::io::Error) -> Self {
        RegistryError::Io(error)
    }
}

pub struct LocalServerRegistry {
    path: PathBuf,
    servers: Vec<StoredLocalServer>,
    removed_host_ids: Vec<String>,
    read_only: bool,
}

impl LocalServerRegistry {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), servers: vec![], removed_host_ids: vec![], read_only: false }
    }

    pub fn servers(&self) -> &[StoredLocalServer] {
        &self.servers
    }
    pub fn removed_host_ids(&self) -> &[String] {
        &self.removed_host_ids
    }
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn load(&mut self) -> Result<(), RegistryError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                self.read_only = true;
                return Err(e.into());
            }
        };
        let contents = String::from_utf8_lossy(&bytes).into_owned();
        if contents.replace('\0', "").trim().is_empty() {
            let aside = format!("{}.corrupt-{}", self.path.display(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
            let _ = std::fs::rename(&self.path, aside);
            return Ok(());
        }
        let text = contents.strip_prefix('\u{feff}').unwrap_or(&contents);
        let file: Option<RegistryFile> = serde_json::from_str(text).ok().filter(|f: &RegistryFile| f.version == 1 && f.servers.iter().all(|s| is_folder_id(&s.id)));
        let Some(file) = file else {
            self.read_only = true;
            return Err(RegistryError::Unreadable(self.path.display().to_string()));
        };
        self.servers = file.servers;
        self.removed_host_ids = file.removed_host_ids;
        Ok(())
    }

    pub fn find(&self, id: &str) -> Option<&StoredLocalServer> {
        self.servers.iter().find(|s| s.id == id)
    }
    pub fn find_by_server_id(&self, server_id: &str) -> Option<&StoredLocalServer> {
        self.servers.iter().find(|s| s.server_id.as_deref() == Some(server_id))
    }

    pub fn add(&mut self, server: StoredLocalServer, limit: usize) -> Result<(), RegistryError> {
        if self.servers.len() >= limit {
            return Err(RegistryError::Limit(limit));
        }
        let mut servers = self.servers.clone();
        servers.push(server);
        self.write(servers, self.removed_host_ids.clone())
    }

    pub fn update(&mut self, id: &str, change: impl FnOnce(&mut StoredLocalServer)) -> Result<(), RegistryError> {
        let mut servers = self.servers.clone();
        if let Some(server) = servers.iter_mut().find(|s| s.id == id) {
            change(server);
        }
        self.write(servers, self.removed_host_ids.clone())
    }

    pub fn remove(&mut self, id: &str, removed_host_id: Option<&str>) -> Result<(), RegistryError> {
        let servers = self.servers.iter().filter(|s| s.id != id).cloned().collect();
        let mut removed = self.removed_host_ids.clone();
        if let Some(host) = removed_host_id
            && !removed.iter().any(|r| r == host)
        {
            removed.push(host.to_owned());
        }
        self.write(servers, removed)
    }

    pub fn forget_removed_host(&mut self, host_id: &str) -> Result<(), RegistryError> {
        let removed = self.removed_host_ids.iter().filter(|r| *r != host_id).cloned().collect();
        self.write(self.servers.clone(), removed)
    }

    fn write(&mut self, servers: Vec<StoredLocalServer>, removed_host_ids: Vec<String>) -> Result<(), RegistryError> {
        if self.read_only {
            return Err(RegistryError::ReadOnly);
        }
        let file = RegistryFile { version: 1, servers, removed_host_ids };
        let mut text = serde_json::to_string(&file).map_err(|e| RegistryError::Io(e.into()))?;
        text.push('\n');
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::files::write_atomic(&self.path, text.as_bytes(), Some(0o600))?;
        self.servers = file.servers;
        self.removed_host_ids = file.removed_host_ids;
        Ok(())
    }
}

// ---------- child process ----------

#[derive(Debug)]
pub enum StartError {
    Spawn(std::io::Error),
    /// The child ended or timed out before the ready line.
    NotStarted,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Spawn(e) => write!(f, "{e}"),
            StartError::NotStarted => write!(f, "The server on this computer did not start."),
        }
    }
}

pub struct SpawnSpec {
    pub executable: String,
    pub args: Vec<String>,
    /// Full environment of the child. Build it with `child_environment`.
    pub env: HashMap<String, String>,
    pub ready_timeout: Duration,
}

/// `childEnvironment`: the parent environment without `ELECTRON_RUN_AS_NODE` and `CODEBOT_DEV_*`,
/// plus provider homes and the local-server variables.
pub fn child_environment(
    parent: impl IntoIterator<Item = (String, String)>,
    provider_homes: &HashMap<String, String>,
    name: &str,
    agent_root: &str,
    runtime_root: &str,
    secret: &str,
) -> HashMap<String, String> {
    let mut environment: HashMap<String, String> = parent.into_iter().filter(|(k, _)| k != "ELECTRON_RUN_AS_NODE" && !k.starts_with("CODEBOT_DEV_")).collect();
    environment.extend(provider_homes.clone());
    environment.insert(env::CHILD.into(), "1".into());
    environment.insert(env::AGENT_ROOT.into(), agent_root.into());
    environment.insert(env::RUNTIME_ROOT.into(), runtime_root.into());
    environment.insert(env::NAME.into(), name.into());
    environment.insert(env::SECRET.into(), secret.into());
    environment
}

/// A running child. Dropping it kills the process (`kill_on_drop`) and ends the reader task.
pub struct RunningServer {
    child: Child,
    control: Option<ChildStdin>,
    reader: JoinHandle<()>,
    pub ready: Ready,
    working: Arc<Mutex<Vec<Value>>>,
}

impl RunningServer {
    pub async fn start(spec: SpawnSpec) -> Result<Self, StartError> {
        let mut command = Command::new(&spec.executable);
        command
            .args(&spec.args)
            .env_clear()
            .envs(&spec.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command.spawn().map_err(StartError::Spawn)?;
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let control = child.stdin.take();
        let working = Arc::new(Mutex::new(Vec::new()));
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Ready>();
        let shared = working.clone();
        let reader = tokio::spawn(async move {
            // Keep stderr drained so the child never blocks on a full pipe.
            let drain = tokio::spawn(async move {
                let mut sink = tokio::io::sink();
                let _ = tokio::io::copy(&mut stderr, &mut sink).await;
            });
            let mut ready_tx = Some(ready_tx);
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(working) = parse_working_line(&line) {
                    *shared.lock().unwrap() = working;
                } else if let Some(ready) = parse_ready_line(&line)
                    && let Some(tx) = ready_tx.take()
                {
                    let _ = tx.send(ready);
                }
            }
            drain.abort();
        });
        let mut server = Self { child, control, reader, ready: placeholder_ready(), working };
        match tokio::time::timeout(spec.ready_timeout, ready_rx).await {
            Ok(Ok(ready)) => {
                server.ready = ready;
                Ok(server)
            }
            _ => {
                server.stop(Duration::from_millis(200)).await;
                Err(StartError::NotStarted)
            }
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The exit status when the child has ended, without waiting.
    pub fn try_exit(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    pub fn working_agents(&self) -> Vec<Value> {
        self.working.lock().unwrap().clone()
    }

    /// Sends one control command (`formatLocalServerCommand`: JSON and a newline).
    pub async fn send(&mut self, command: &Value) -> std::io::Result<()> {
        let Some(control) = self.control.as_mut() else {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "control pipe closed"));
        };
        control.write_all(format!("{command}\n").as_bytes()).await?;
        control.flush().await
    }

    /// Resolves with the exit status when the child ends by itself.
    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }

    /// `terminate`: close the control pipe, ask politely (SIGTERM), kill after the grace time.
    pub async fn stop(&mut self, grace: Duration) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            self.reader.abort();
            return;
        }
        self.control = None;
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
        }
        if tokio::time::timeout(grace, self.child.wait()).await.is_err() {
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
        }
        self.reader.abort();
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn placeholder_ready() -> Ready {
    Ready { server_id: String::new(), server_name: String::new(), api_url: String::new(), fingerprint: String::new(), public_key: String::new(), owner_member_id: String::new() }
}

/// The folders of a local server under the user data root (`#paths` in TS keeps them by registry id).
pub fn server_folder(root: &Path, id: &str) -> PathBuf {
    root.join(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: &str = r#"CODEBOT_LOCAL_SERVER_READY {"serverId":"s1","serverName":"Home","apiUrl":"http://127.0.0.1:4555","fingerprint":"f","publicKey":"k","ownerMemberId":"m"}"#;

    #[test]
    fn ready_line() {
        let ready = parse_ready_line(READY).unwrap();
        assert_eq!((ready.server_id.as_str(), api_port(&ready.api_url)), ("s1", Some(4555)));
        assert!(parse_ready_line(&READY.replace("127.0.0.1", "example.com")).is_none());
        assert!(parse_ready_line("hello").is_none());
        assert!(is_local_development_api("http://localhost:3/x"));
        assert!(!is_local_development_api("https://localhost"));
        assert!(!is_local_development_api("http://localhost.evil.com"));
        assert_eq!(parse_working_line("CODEBOT_LOCAL_SERVER_WORKING [1,2]").unwrap().len(), 2);
    }

    /// `JSON.stringify` writes a name cut inside an emoji as a lone surrogate escape; `JSON.parse` reads the line, so the
    /// Rust side reads it too (with U+FFFD) instead of dropping the ready or working line.
    #[test]
    fn lines_with_a_lone_surrogate_are_read() {
        let ready = parse_ready_line(&READY.replace(r#""Home""#, r#""Home \ud83c""#)).unwrap();
        assert_eq!(ready.server_name, "Home \u{FFFD}");
        let working = parse_working_line(r#"CODEBOT_LOCAL_SERVER_WORKING [{"title":"Plan \ud83c"}]"#).unwrap();
        assert_eq!(working, vec![serde_json::json!({"title": "Plan \u{FFFD}"})]);
    }

    #[test]
    fn restart_rule() {
        let mut tracker = RestartTracker::default();
        let now = Instant::now();
        assert_eq!(tracker.on_exit("a", now), Some(RESTART_DELAY));
        assert!(tracker.on_exit("a", now).is_some());
        assert!(tracker.on_exit("a", now).is_some());
        assert!(tracker.on_exit("a", now).is_none());
        assert!(tracker.on_exit("b", now).is_some());
    }

    #[test]
    fn registry_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCAL_SERVERS_FILE);
        let mut registry = LocalServerRegistry::new(&path);
        registry.load().unwrap();
        let server = |id: &str| StoredLocalServer {
            id: id.into(),
            name: "n".into(),
            created_at: "t".into(),
            encrypted_secret: "e".into(),
            server_id: None,
            fingerprint: None,
            public_key: None,
        };
        let id = "0123abcd-0123-0123-0123-0123456789ab";
        registry.add(server(id), 5).unwrap();
        assert!(registry.add(server("x"), 1).is_err());
        registry.update(id, |s| s.server_id = Some("sid".into())).unwrap();
        registry.remove("nope", Some("host1")).unwrap();
        let mut again = LocalServerRegistry::new(&path);
        again.load().unwrap();
        assert_eq!(again.find_by_server_id("sid").unwrap().id, id);
        assert_eq!(again.removed_host_ids(), ["host1"]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("{\"version\":1,\"servers\":[{\"id\":") && text.ends_with("}\n"), "{text}");
        std::fs::write(&path, "{ not json").unwrap();
        let mut broken = LocalServerRegistry::new(&path);
        assert!(broken.load().is_err() && broken.read_only());
        assert!(matches!(broken.remove(id, None), Err(RegistryError::ReadOnly)));
    }

    #[tokio::test]
    async fn ports() {
        let port = find_free_port().await.unwrap();
        assert!(!port_is_open(port, Duration::from_millis(300)).await);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        assert!(port_is_open(port, Duration::from_secs(1)).await);
        drop(listener);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_ready_send_and_stop() {
        let script = format!("echo '{READY}'; echo 'CODEBOT_LOCAL_SERVER_WORKING [1]'; while read line; do echo got:$line >&2; done; sleep 30");
        let env = child_environment([("PATH".to_owned(), std::env::var("PATH").unwrap_or_default()), ("CODEBOT_DEV_X".into(), "1".into())], &HashMap::new(), "n", "/a", "/r", "s");
        assert!(!env.contains_key("CODEBOT_DEV_X") && env[env::CHILD] == "1");
        let spec = SpawnSpec { executable: "/bin/sh".into(), args: vec!["-c".into(), script], env, ready_timeout: Duration::from_secs(10) };
        let mut server = RunningServer::start(spec).await.unwrap();
        assert_eq!(server.ready.server_id, "s1");
        server.send(&serde_json::json!({"type":"unpublish"})).await.unwrap();
        let started = Instant::now();
        server.stop(Duration::from_secs(5)).await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(server.wait().await.is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_that_never_gets_ready() {
        let env = HashMap::from([("PATH".to_owned(), std::env::var("PATH").unwrap_or_default())]);
        let spec = SpawnSpec { executable: "/bin/sh".into(), args: vec!["-c".into(), "echo hi; sleep 30".into()], env, ready_timeout: Duration::from_millis(300) };
        assert!(matches!(RunningServer::start(spec).await, Err(StartError::NotStarted)));
    }
}
