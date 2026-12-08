//! Permission read over MCP: start the driver's `mcp --socket <address>` proxy, ask `check_permissions` (macOS) or list tools
//! (others, plus the Wayland health check), then close it. Port of `readPermissionsOverMcpEffect`, `readPermissionResult`,
//! `grantedIn`, `waylandBackendFailed` in cua-driver-runtime.ts. MCP stdio framing is one JSON message per line.

use crate::cua::{EMBEDDED_ENV, VENDOR_CALLS_OFF};
use crate::permissions::{ComputerUsePermission, MacPermissionId, required_permissions};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

pub const PERMISSION_TIMEOUT: Duration = Duration::from_secs(10);
pub const WAYLAND_INPUT_CHECK_TIMEOUT: Duration = Duration::from_secs(4);
pub const WAYLAND_BACKEND_CHECK: &str = "wayland_backend";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRead {
    pub permissions: Vec<ComputerUsePermission>,
    pub wayland_input_refused: bool,
}

/// `getDefaultEnvironment()` of the MCP SDK.
fn default_environment() -> Vec<(String, String)> {
    let names: &[&str] = if cfg!(windows) {
        &["APPDATA", "HOMEDRIVE", "HOMEPATH", "LOCALAPPDATA", "PATH", "PROCESSOR_ARCHITECTURE", "SYSTEMDRIVE", "SYSTEMROOT", "TEMP", "USERNAME", "USERPROFILE", "PROGRAMFILES"]
    } else {
        &["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"]
    };
    names.iter().filter_map(|n| std::env::var(n).ok().filter(|v| !v.starts_with("()")).map(|v| ((*n).to_string(), v))).collect()
}

fn granted_in(source: &Value, id: MacPermissionId) -> bool {
    let keys: &[&str] = match id {
        MacPermissionId::ScreenRecording => &["screen_recording", "screenRecording", "screen_capture", "screenCapture"],
        MacPermissionId::Accessibility => &["accessibility"],
    };
    for key in keys {
        match source.get(key) {
            Some(Value::Bool(b)) => return *b,
            Some(Value::String(s)) => return s == "granted" || s == "authorized",
            Some(Value::Object(o)) => {
                if let Some(Value::Bool(b)) = o.get("granted") {
                    return *b;
                }
            }
            _ => {}
        }
    }
    false
}

/// `readPermissionResult`: `structuredContent` if it is an object, else the result itself.
pub fn read_permission_result(result: &Value, platform: &str) -> Vec<ComputerUsePermission> {
    let source = match result.get("structuredContent") {
        Some(s) if s.is_object() => s.clone(),
        _ if result.is_object() => result.clone(),
        _ => json!({}),
    };
    required_permissions(platform).iter().map(|&id| ComputerUsePermission { id, granted: granted_in(&source, id) }).collect()
}

pub fn wayland_backend_failed(result: &Value) -> bool {
    result
        .get("structuredContent")
        .and_then(|s| s.get("checks"))
        .and_then(Value::as_array)
        .is_some_and(|checks| checks.iter().any(|c| c.get("name").and_then(Value::as_str) == Some(WAYLAND_BACKEND_CHECK) && c.get("status").and_then(Value::as_str) == Some("fail")))
}

struct Session {
    child: Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next: u64,
}

impl Session {
    async fn notify(&mut self, method: &str) -> Result<(), String> {
        self.send(json!({ "jsonrpc": "2.0", "method": method })).await
    }
    async fn send(&mut self, message: Value) -> Result<(), String> {
        self.stdin.write_all(format!("{message}\n").as_bytes()).await.map_err(|e| e.to_string())?;
        self.stdin.flush().await.map_err(|e| e.to_string())
    }
    /// Send a request and wait for the answer with the same id. Server notifications in between are skipped.
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await?;
        loop {
            let line = self.lines.next_line().await.map_err(|e| e.to_string())?.ok_or("MCP connection closed")?;
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            if message.get("id") != Some(&json!(id)) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(error.get("message").and_then(Value::as_str).unwrap_or("MCP error").to_string());
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

async fn run(command: &Path, args: &[String], platform: &str, wayland: bool) -> Result<PermissionRead, String> {
    let mut cmd = Command::new(command);
    cmd.args(args).env_clear().envs(default_environment()).env(EMBEDDED_ENV, "1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    for (k, v) in VENDOR_CALLS_OFF {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let mut s = Session { child, stdin, lines: BufReader::new(stdout).lines(), next: 0 };
    let result = async {
        s.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "codebot-computer-use", "version": "1" } })).await?;
        s.notify("notifications/initialized").await?;
        if required_permissions(platform).is_empty() {
            s.request("tools/list", json!({})).await?;
            let refused = if wayland {
                tokio::time::timeout(WAYLAND_INPUT_CHECK_TIMEOUT, s.request("tools/call", json!({ "name": "health_report", "arguments": { "include": [WAYLAND_BACKEND_CHECK] } })))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .is_some_and(|r| wayland_backend_failed(&r))
            } else {
                false
            };
            return Ok(PermissionRead { permissions: vec![], wayland_input_refused: refused });
        }
        let result = s.request("tools/call", json!({ "name": "check_permissions", "arguments": {} })).await?;
        Ok(PermissionRead { permissions: read_permission_result(&result, platform), wayland_input_refused: false })
    };
    let outcome = match tokio::time::timeout(PERMISSION_TIMEOUT, result).await {
        Ok(r) => r,
        Err(_) => Err("The Computer Use driver did not answer the permission check in time.".to_string()),
    };
    drop(s.stdin);
    let _ = s.child.start_kill();
    let _ = s.child.wait().await;
    outcome
}

/// Reads permissions from the driver. Replaceable so tests can answer without a real driver.
pub trait PermissionReader: Send + Sync {
    fn read<'a>(&'a self, command: &'a Path, args: &'a [String], platform: &'a str, wayland: bool) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PermissionRead, String>> + Send + 'a>>;
}

pub struct McpPermissionReader;

impl PermissionReader for McpPermissionReader {
    fn read<'a>(&'a self, command: &'a Path, args: &'a [String], platform: &'a str, wayland: bool) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PermissionRead, String>> + Send + 'a>> {
        Box::pin(run(command, args, platform, wayland))
    }
}
