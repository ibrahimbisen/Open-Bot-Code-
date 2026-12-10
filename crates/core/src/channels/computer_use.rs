//! `computerUse` (`IPC_ENDPOINTS.computerUse`), owner WS-B (was WS). Electron: `src/main/ipc/computer-use-handlers.ts`.
//!
//! The core answers `computer-use:get-state` (`runCauseEffect(cuaDriver.state())`). The five other requests need the
//! calling window or a window of their own (the permission help window, the app drag, the Finder reveal): the shell
//! answers them (`crates/tauri-shell/src/ws_groups/computer_use.rs`) and reads the state from here. The event
//! `computer-use:highlight-placement` is sent by Electron's highlight controller, which has no Rust owner yet.
//!
//! The Computer Use driver: one [`Supervisor`] of `codebot_remote` per process ([`ComputerUse::shared`]), made with
//! the options of `application-services.ts` (`resolveCuaDriver`, `resolveCuaDriverEndpoint`, `cuaDriverCommandAlias`,
//! `isSupportedCuaDriverTarget`, the bundle id, the diagnostics log `logs/remote/cua-driver.log`). It is made at the
//! first call, so nothing starts the driver before something asks for the state. `CODEBOT_RUST_REMOTE` (Electron's
//! choice between its TS runtime and the Rust host) is not read: the Tauri app has only this runtime, and it answers
//! as Electron's default path does: the message is the English source text of its key (`renderRustState`).
//!
//! Known differences: Electron resolves the driver again at each check while it has none (`resolveExecutable`); here
//! the driver is resolved once, when the supervisor is made. The Linux `foregroundInput` and the agent display
//! environment are not set (Electron's Linux display checks are not ported).
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, Registry};
use codebot_remote::cua;
use codebot_remote::mcp::{McpPermissionReader, PermissionReader};
use codebot_remote::permissions::ComputerUseState;
use codebot_remote::process::{RealSpawner, Spawner};
use codebot_remote::supervisor::{Event, Options, Supervisor};
use serde_json::{Map, Value};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::{OnceCell, mpsc};

/// `computerUse.getState`.
pub const GET_STATE: &str = "computer-use:get-state";

pub const GROUP: Group =
    Group { name: "computerUse", requests: &["computer-use:get-state"], remote: &[], events: &[], register };

/// `TEARDOWN_ORDER.cuaDriver`.
const TEARDOWN_ORDER: f64 = 110.5;
/// `PACKAGED_BUNDLE_IDENTIFIER` of `application-services.ts`.
const PACKAGED_BUNDLE_IDENTIFIER: &str = "app.codebot.desktop";
/// `DEVELOPMENT_BUNDLE_IDENTIFIER` of `application-services.ts` (Electron's own id in a development run).
const DEVELOPMENT_BUNDLE_IDENTIFIER: &str = "com.github.Electron";
/// `MAX_LOG_BYTES` of `remote-diagnostics.ts`.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

fn register(registry: &mut Registry, context: &Context) {
    let computer_use = ComputerUse::shared(context);
    let stop = Arc::clone(&computer_use);
    context.on_shutdown(TEARDOWN_ORDER, "the Computer Use driver", move || async move { stop.stop().await });
    registry.register(GET_STATE, move |_call: Call| {
        let computer_use = Arc::clone(&computer_use);
        async move { Ok::<_, RpcError>(computer_use.state().await) }
    });
}

/// The Computer Use driver of the process (Electron's `cuaDriver`), made at its first use.
pub struct ComputerUse {
    options: Options,
    spawner: Arc<dyn Spawner>,
    reader: Arc<dyn PermissionReader>,
    log_directory: PathBuf,
    supervisor: OnceCell<Supervisor>,
}

impl ComputerUse {
    /// The one driver of the core (`Context::shared`), with the app's options.
    pub fn shared(context: &Context) -> Arc<Self> {
        context.shared(|context| {
            Self::new(app_options(context), Arc::new(RealSpawner), Arc::new(McpPermissionReader), &context.user_data)
        })
    }

    /// A driver with these options and processes (tests give fakes).
    pub fn new(
        options: Options,
        spawner: Arc<dyn Spawner>,
        reader: Arc<dyn PermissionReader>,
        user_data: &Path,
    ) -> Self {
        Self {
            options,
            spawner,
            reader,
            log_directory: user_data.join("logs").join("remote"),
            supervisor: OnceCell::new(),
        }
    }

    /// The supervisor, made at the first call (its diagnostics go to `logs/remote/cua-driver.log`).
    pub async fn supervisor(&self) -> &Supervisor {
        self.supervisor
            .get_or_init(|| async {
                let (events, mut received) = mpsc::channel::<Event>(256);
                let directory = self.log_directory.clone();
                tokio::spawn(async move {
                    while let Some(event) = received.recv().await {
                        if let Event::Diagnostic(message) = event {
                            let directory = directory.clone();
                            let write = move || append_diagnostic(&directory, "cua-driver", &message);
                            if let Ok(Err(error)) = tokio::task::spawn_blocking(write).await {
                                tracing::debug!(%error, "The Computer Use diagnostics were not written.");
                            }
                        }
                    }
                });
                Supervisor::new(
                    self.options.clone(),
                    Arc::clone(&self.spawner),
                    Arc::clone(&self.reader),
                    events,
                    Arc::new(AtomicBool::new(false)),
                )
            })
            .await
    }

    /// `computerUse.getState`: `cuaDriver.state()` as the renderer gets it.
    pub async fn state(&self) -> Value {
        render_state(&self.supervisor().await.state().await)
    }

    /// `cuaDriver.stop()` at the quit (only when the driver was made).
    pub async fn stop(&self) {
        if let Some(supervisor) = self.supervisor.get() {
            supervisor.stop().await;
        }
    }
}

/// Node's `process.platform`.
pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// Node's `process.arch`.
pub fn node_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    }
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The options of `new CuaDriverRuntime({...})` in `application-services.ts`.
fn app_options(context: &Context) -> Options {
    let platform = node_platform();
    let user_data = context.user_data.to_string_lossy().into_owned();
    let input = cua::ArtifactInput {
        is_packaged: context.packaged,
        // `process.resourcesPath` (read when packaged) and `resolve(__dirname, "../..")` (the repository).
        resources_path: context.resources.clone().unwrap_or_default(),
        source_root: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")),
        platform: platform.to_owned(),
        architecture: node_architecture().to_owned(),
        home_directory: std::env::home_dir().unwrap_or_default(),
        path_variable: variable("PATH"),
        overrides: [variable("CODEBOT_CUA_DRIVER_PATH"), variable("CUA_DRIVER_PATH")].into_iter().flatten().collect(),
        install_directory: variable("CUA_DRIVER_RS_INSTALL_DIR")
            .or_else(|| variable("CUA_DRIVER_BIN_DIR"))
            .map(PathBuf::from),
        local_app_data_directory: variable("LOCALAPPDATA").map(PathBuf::from),
        applications_directory: Some(PathBuf::from("/Applications")),
    };
    let temporary = std::env::temp_dir().to_string_lossy().into_owned();
    let endpoint = cua::resolve_endpoint(platform, &user_data, &temporary, variable("XDG_RUNTIME_DIR").as_deref())
        .unwrap_or_else(|_| cua::Endpoint::UnixSocket { directory: temporary.clone() });
    let host_bundle_id = if context.packaged { PACKAGED_BUNDLE_IDENTIFIER } else { DEVELOPMENT_BUNDLE_IDENTIFIER };
    let mut options = Options::new(
        cua::resolve_driver(&input),
        endpoint,
        platform,
        cua::is_supported_target(platform, node_architecture()),
        host_bundle_id,
    );
    options.command_alias = cua::command_alias(platform, context.packaged, variable("APPIMAGE").as_deref(), &user_data);
    options
}

/// The English source texts of the state messages (`packages/i18n/src/messages/en/status/computerUse.ts`; a test
/// compares them with that file).
const STATUS_TEXTS: &[(&str, &str)] = &[
    ("status.computerUse.driverNotStarted", "The Computer Use driver did not start. {reason}"),
    ("status.computerUse.driverStoppedBeforeAnswer", "The Computer Use driver stopped before it could answer."),
    ("status.computerUse.driverNoAnswer", "The Computer Use driver did not answer. {reason}"),
    ("status.computerUse.driverStopped", "The Computer Use driver stopped."),
    ("status.computerUse.unsupported", "Computer Use is available on macOS, Windows and Linux."),
    ("status.computerUse.driverMissing", "This build of OpenBot Code carries no Computer Use driver."),
    (
        "status.computerUse.inputRefused",
        "On this desktop, OpenBot Code cannot type or click in other apps. For tasks on websites, ask the agent to use the OpenBot Code browser.",
    ),
];

/// `sourceText(key, values)` for [`STATUS_TEXTS`]: `{name}` filled with the value, an unknown placeholder kept, an
/// unknown key given back as the key.
pub fn source_text(key: &str, values: &Map<String, Value>) -> String {
    let Some((_, template)) = STATUS_TEXTS.iter().find(|(name, _)| *name == key) else { return key.to_owned() };
    let mut out = String::with_capacity(template.len());
    let mut rest = *template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let length = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
        let named = length > 0 && after[length..].starts_with('}');
        match values.get(&after[..length]).filter(|_| named) {
            Some(Value::String(text)) => {
                out.push_str(text);
                rest = &after[length + 1..];
            }
            Some(other) => {
                out.push_str(&other.to_string());
                rest = &after[length + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `renderRustState`: the state with its message as text and without `messageArgs`.
pub fn render_state(state: &ComputerUseState) -> Value {
    let values = match &state.message_args {
        Some(Value::Object(values)) => values.clone(),
        _ => Map::new(),
    };
    let mut rendered = Map::new();
    rendered.insert("status".into(), serde_json::to_value(state.status).unwrap_or(Value::Null));
    rendered.insert("permissions".into(), serde_json::to_value(&state.permissions).unwrap_or(Value::Null));
    let message = state.message.as_deref().map_or(Value::Null, |key| Value::String(source_text(key, &values)));
    rendered.insert("message".into(), message);
    Value::Object(rendered)
}

/// `redactDiagnosticLine`: `redactText` (the app's secret values and its patterns), then [`token_rule`].
fn redact_line(line: &str) -> String {
    token_rule(&codebot_runtime::redaction::redact_text(line))
}

/// `.replace(/token[=: ]+[A-Za-z0-9._-]{8,}/giu, "[redacted]")`.
fn token_rule(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut start = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("token") {
        let at = search + found;
        let mut end = at + "token".len();
        let separators = bytes[end..].iter().take_while(|byte| matches!(byte, b'=' | b':' | b' ')).count();
        end += separators;
        let value = bytes[end..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
            .count();
        if separators > 0 && value >= 8 {
            out.push_str(&line[start..at]);
            out.push_str("[redacted]");
            start = end + value;
            search = start;
        } else {
            search = at + 1;
        }
    }
    out.push_str(&line[start..]);
    out
}

/// `appendRemoteDiagnosticLog(directory, name, message)`: one log file per name, moved to `<name>.log.1` at 1 MiB.
pub fn append_diagnostic(directory: &Path, name: &str, message: &str) -> std::io::Result<()> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' })
        .take(80)
        .collect();
    let clean = message.split('\n').map(redact_line).collect::<Vec<_>>().join("\n");
    if clean.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(directory)?;
    let path = directory.join(format!("{safe}.log"));
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() >= MAX_LOG_BYTES) {
        let _ = std::fs::rename(&path, directory.join(format!("{safe}.log.1")));
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?.write_all(clean.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_remote::mcp::PermissionRead;
    use codebot_remote::permissions::{ComputerUsePermission, ComputerUseStatus, MacPermissionId};
    use codebot_remote::process::SpawnSpec;
    use serde_json::json;
    use std::future::Future;
    use std::pin::Pin;

    /// The texts of [`STATUS_TEXTS`] are those of the TS message file.
    #[test]
    fn the_status_texts_are_the_english_source_texts() {
        let file = include_str!("../../../../packages/i18n/src/messages/en/status/computerUse.ts");
        let flat = file.split_whitespace().collect::<Vec<_>>().join(" ");
        for (key, text) in STATUS_TEXTS {
            assert!(flat.contains(&format!("\"{key}\": \"{text}\"")), "{key}");
        }
    }

    #[test]
    fn a_state_is_rendered_like_render_rust_state() {
        let state = ComputerUseState {
            status: ComputerUseStatus::Error,
            permissions: vec![ComputerUsePermission { id: MacPermissionId::ScreenRecording, granted: false }],
            message: Some("status.computerUse.driverNotStarted".into()),
            message_args: Some(json!({ "reason": "spawn ENOENT" })),
        };
        assert_eq!(
            render_state(&state).to_string(),
            r#"{"status":"error","permissions":[{"id":"screen-recording","granted":false}],"message":"The Computer Use driver did not start. spawn ENOENT"}"#
        );
        let ready = ComputerUseState {
            status: ComputerUseStatus::Ready,
            permissions: vec![],
            message: None,
            message_args: None,
        };
        assert_eq!(render_state(&ready), json!({ "status": "ready", "permissions": [], "message": null }));
        let unknown = ComputerUseState { message: Some("status.other".into()), ..ready };
        assert_eq!(render_state(&unknown)["message"], "status.other");
        assert_eq!(
            source_text("status.computerUse.driverNoAnswer", &Map::new()),
            "The Computer Use driver did not answer. {reason}"
        );
    }

    #[test]
    fn diagnostic_lines_hide_tokens() {
        assert_eq!(token_rule("token=abcdefgh1 rest"), "[redacted] rest");
        assert_eq!(token_rule("Token: abc.def_ghi-j and TOKEN short"), "[redacted] and TOKEN short");
        assert_eq!(token_rule("x TOKEN = abcdefgh"), "x [redacted]");
        assert_eq!(token_rule("tokenabcdefghij"), "tokenabcdefghij");
        assert_eq!(token_rule("token=abc"), "token=abc");
        assert_eq!(token_rule("token=[redacted] rest"), "token=[redacted] rest");
        // `redactText` first, as `redactDiagnosticLine`: the value never reaches the log.
        assert!(!redact_line("token=abcdefgh1 rest").contains("abcdefgh1"));
    }

    #[test]
    fn the_diagnostics_log_is_appended_and_moved_at_one_mebibyte() {
        let folder = tempfile::tempdir().unwrap();
        append_diagnostic(folder.path(), "cua driver", "line one\n").unwrap();
        append_diagnostic(folder.path(), "cua driver", "").unwrap();
        append_diagnostic(folder.path(), "cua driver", "line two\n").unwrap();
        let path = folder.path().join("cua-driver.log");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line one\nline two\n");
        std::fs::write(&path, vec![b'x'; MAX_LOG_BYTES as usize]).unwrap();
        append_diagnostic(folder.path(), "cua driver", "after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
        assert!(folder.path().join("cua-driver.log.1").exists());
    }

    struct NoProcess;
    impl Spawner for NoProcess {
        fn spawn(&self, _spec: &SpawnSpec) -> std::io::Result<tokio::process::Child> {
            panic!("the driver must not start")
        }
    }

    struct NoRead;
    impl PermissionReader for NoRead {
        fn read<'a>(
            &'a self,
            _command: &'a Path,
            _args: &'a [String],
            _platform: &'a str,
            _wayland: bool,
        ) -> Pin<Box<dyn Future<Output = Result<PermissionRead, String>> + Send + 'a>> {
            panic!("no permission read")
        }
    }

    fn computer_use(platform: &str, supported: bool, user_data: &Path) -> ComputerUse {
        let endpoint = cua::Endpoint::UnixSocket { directory: user_data.join("socket").to_string_lossy().into_owned() };
        let options = Options::new(None, endpoint, platform, supported, DEVELOPMENT_BUNDLE_IDENTIFIER);
        ComputerUse::new(options, Arc::new(NoProcess), Arc::new(NoRead), user_data)
    }

    /// `CuaDriverRuntime.state()` without a driver to start (the TS `initialState`).
    #[tokio::test]
    async fn the_state_without_a_driver_to_start() {
        let folder = tempfile::tempdir().unwrap();
        let unsupported = computer_use("freebsd", false, folder.path());
        assert_eq!(
            unsupported.state().await,
            json!({ "status": "unsupported", "permissions": [],
                "message": "Computer Use is available on macOS, Windows and Linux." })
        );
        let missing = computer_use("darwin", true, folder.path());
        assert_eq!(
            missing.state().await,
            json!({ "status": "driver-missing",
                "permissions": [{ "id": "screen-recording", "granted": false }, { "id": "accessibility", "granted": false }],
                "message": "This build of OpenBot Code carries no Computer Use driver." })
        );
        missing.stop().await;
        computer_use("darwin", true, folder.path()).stop().await;
    }
}
