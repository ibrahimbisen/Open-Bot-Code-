//! Computer Use (cua-driver) pure rules: where the driver is, where its socket lives, how it is started.
//! Mirrors src/main/cua-driver-artifact.ts and the endpoint/args/env parts of src/main/cua-driver-runtime.ts.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const SOCKET_FILE: &str = "driver.sock";
pub const TAP_SOCKET_FILE: &str = "tap.sock";
pub const READY_TIMEOUT_MS: u64 = 20_000;
pub const READY_POLL_MS: u64 = 200;
pub const RECHECK_DELAYS_MS: [u64; 5] = [2_000, 5_000, 15_000, 30_000, 60_000];
pub const RECHECK_STABLE_MS: u64 = 5 * 60_000;

pub const EMBEDDED_ENV: &str = "CUA_DRIVER_EMBEDDED";
pub const PARENT_LIVENESS_ENV: &str = "CUA_DRIVER_PARENT_LIVENESS_STDIN";
pub const HOST_BUNDLE_ID_ENV: &str = "CUA_DRIVER_HOST_BUNDLE_ID";
pub const VENDOR_CALLS_OFF: [(&str, &str); 2] = [("CUA_DRIVER_RS_TELEMETRY_ENABLED", "0"), ("CUA_DRIVER_RS_UPDATE_CHECK", "0")];

pub fn is_supported_target(platform: &str, architecture: &str) -> bool {
    match platform {
        "darwin" => matches!(architecture, "arm64" | "x64"),
        "win32" | "linux" => matches!(architecture, "x64" | "arm64"),
        _ => false,
    }
}

pub fn executable_name(platform: &str) -> &'static str {
    if platform == "win32" { "cua-driver.exe" } else { "cua-driver" }
}

#[derive(Debug, Clone, Default)]
pub struct ArtifactInput {
    pub is_packaged: bool,
    pub resources_path: PathBuf,
    pub source_root: PathBuf,
    pub platform: String,
    pub architecture: String,
    pub home_directory: PathBuf,
    pub path_variable: Option<String>,
    pub overrides: Vec<String>,
    pub install_directory: Option<PathBuf>,
    pub local_app_data_directory: Option<PathBuf>,
    pub applications_directory: Option<PathBuf>,
}

/// Candidate driver paths in TS order. A packaged build reads only its own copy.
pub fn candidate_paths(input: &ArtifactInput) -> Vec<PathBuf> {
    let name = executable_name(&input.platform);
    let mut out = vec![];
    if input.is_packaged {
        out.push(input.resources_path.join("cua-driver").join(&input.platform).join(&input.architecture).join(name));
        return out;
    }
    for over in &input.overrides {
        let trimmed = over.trim();
        if !trimmed.is_empty() && is_absolute_any(trimmed) {
            out.push(PathBuf::from(trimmed));
        }
    }
    out.push(input.source_root.join("build").join("cua-driver").join(&input.platform).join(&input.architecture).join(name));
    if let Some(dir) = input.install_directory.as_ref().filter(|d| !d.as_os_str().is_empty()) {
        out.push(dir.join(name));
    }
    if input.platform == "darwin"
        && let Some(apps) = input.applications_directory.as_ref().filter(|d| !d.as_os_str().is_empty())
    {
        out.push(apps.join("CuaDriver.app").join("Contents").join("MacOS").join(name));
    }
    if input.platform == "win32" {
        let local = input
            .local_app_data_directory
            .clone()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| input.home_directory.join("AppData").join("Local"));
        out.push(local.join("Programs").join("Cua").join("cua-driver").join("bin").join(name));
        out.push(local.join("Programs").join("trycua").join("cua-driver-rs").join("bin").join(name));
    } else {
        out.push(input.home_directory.join(".local").join("bin").join(name));
    }
    let sep = if cfg!(windows) { ';' } else { ':' };
    for entry in input.path_variable.as_deref().unwrap_or("").split(sep) {
        let trimmed = entry.trim();
        if !trimmed.is_empty() {
            out.push(Path::new(trimmed).join(name));
        }
    }
    out
}

fn is_absolute_any(path: &str) -> bool {
    Path::new(path).is_absolute() || path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// `resolveCuaDriver`: first executable candidate, or `None`.
pub fn resolve_driver(input: &ArtifactInput) -> Option<PathBuf> {
    if !is_supported_target(&input.platform, &input.architecture) {
        return None;
    }
    candidate_paths(input).into_iter().find(|p| is_executable(p))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Endpoint {
    UnixSocket { directory: String },
    WindowsPipe { name: String },
}

impl Endpoint {
    pub fn socket_path(&self) -> String {
        match self {
            Endpoint::WindowsPipe { name } => name.clone(),
            Endpoint::UnixSocket { directory } => Path::new(directory).join(SOCKET_FILE).to_string_lossy().into_owned(),
        }
    }
    pub fn tap_path(&self) -> String {
        match self {
            Endpoint::WindowsPipe { name } => format!("{name}-tap"),
            Endpoint::UnixSocket { directory } => Path::new(directory).join(TAP_SOCKET_FILE).to_string_lossy().into_owned(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `resolveCuaDriverEndpoint`. On Windows the pipe name is random and kept in the profile (`userData/cua-driver/pipe-name`).
pub fn resolve_endpoint(platform: &str, user_data: &str, temp_dir: &str, runtime_dir: Option<&str>) -> std::io::Result<Endpoint> {
    if platform == "win32" {
        return Ok(Endpoint::WindowsPipe { name: windows_pipe_name(Path::new(user_data))? });
    }
    let runtime = runtime_dir.map(str::trim).filter(|d| !d.is_empty() && Path::new(d).is_absolute());
    let parent = if platform == "linux" { runtime.unwrap_or(temp_dir) } else { temp_dir };
    let digest = hex(&Sha256::digest(user_data.as_bytes()))[..12].to_string();
    Ok(Endpoint::UnixSocket { directory: Path::new(parent).join(format!("codebot-cua-{digest}")).to_string_lossy().into_owned() })
}

pub fn valid_windows_pipe_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("\\\\.\\pipe\\codebot-cua-") else { return false };
    rest.len() == 36 && rest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

fn windows_pipe_name(user_data: &Path) -> std::io::Result<String> {
    let file = user_data.join("cua-driver").join("pipe-name");
    if let Ok(text) = std::fs::read_to_string(&file) {
        let stored = text.trim();
        if valid_windows_pipe_name(stored) {
            return Ok(stored.to_string());
        }
    }
    let name = format!("\\\\.\\pipe\\codebot-cua-{}", random_uuid());
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&file, &name)?;
    Ok(name)
}

fn random_uuid() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn max_socket_path_length(platform: &str) -> Option<usize> {
    match platform {
        "darwin" => Some(103),
        "linux" => Some(107),
        _ => None,
    }
}

/// `cuaDriverCommandAlias`: the AppImage mounts somewhere new each launch, so proxies get a stable link.
pub fn command_alias(platform: &str, is_packaged: bool, app_image_path: Option<&str>, user_data: &str) -> Option<PathBuf> {
    if platform != "linux" || !is_packaged || app_image_path.map(str::trim).unwrap_or("").is_empty() {
        return None;
    }
    Some(Path::new(user_data).join("cua-driver").join("cua-driver"))
}

pub fn serve_args(socket_path: &str) -> Vec<String> {
    ["serve", "--socket", socket_path, "--no-overlay"].map(String::from).to_vec()
}

/// Arguments of the short-lived proxy each provider CLI starts (`mcpServerConfig`).
pub fn mcp_args(address: &str) -> Vec<String> {
    ["mcp", "--socket", address].map(String::from).to_vec()
}

/// Environment the daemon needs on top of the parent environment, in TS order.
pub fn daemon_env(platform: &str, host_bundle_id: &str, tap_listening: bool, wayland_session: bool, wayland_env_set: bool) -> Vec<(String, String)> {
    let mut env = vec![(EMBEDDED_ENV.to_string(), "1".to_string()), (PARENT_LIVENESS_ENV.to_string(), "1".to_string())];
    env.extend(VENDOR_CALLS_OFF.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    env.push((HOST_BUNDLE_ID_ENV.to_string(), host_bundle_id.to_string()));
    if platform == "linux" && !wayland_env_set && wayland_session {
        env.push(("CUA_DRIVER_RS_ENABLE_WAYLAND".to_string(), "1".to_string()));
    }
    if platform == "darwin" {
        env.push(("CUA_DRIVER_CLICK_GAP_MS".to_string(), "60".to_string()));
        if tap_listening {
            env.push(("CUA_DRIVER_KEEP_DISPLAY_AWAKE".to_string(), "0".to_string()));
        }
    }
    env
}
