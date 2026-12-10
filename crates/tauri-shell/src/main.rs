//! Tauri 2 shell. Hosts the existing SolidJS renderer; `ipc_invoke` is the single command the
//! Electron-preload shim forwards every `ipcRenderer.invoke(channel, ...args)` to. It forwards to the in-process codebot-core (explorer,
//! catalog and os services); the rest of the app stays on the preview mock for now.
#![allow(clippy::needless_pass_by_value)]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use std::sync::Arc;

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};

// The colour sampler for the page's eyedropper (macOS).
mod color_pick;
mod core;
mod dialogs;
// The kinds (file or folder) of the paths of a native drop.
mod drops;
// The app data folder and the first-run migration from the Electron app (off unless CODEBOT_TAURI_MIGRATE=1).
mod migration;
mod native;
// Dynamic Island, agent dock and Picture in Picture windows (off unless CODEBOT_TAURI_OVERLAYS=1).
mod overlays;
mod prefs;
mod routes;
mod shell;
mod test_render;
mod update;
mod velm;
mod velm_save;
use core::Core;

static STARTED: OnceLock<Instant> = OnceLock::new();

/// Renderer to Rust bridge: `channel` is the Electron IPC channel name, `args` the invoke arguments.
/// Order: the spike and window channels (windows, deep links), then the native shell channels (`native.rs`: links,
/// dialogs, updater), then the app channels built on internal core methods (`routes.rs`: notifications, machine
/// load), then the core methods that are app channels themselves (`codebot_core::domain_endpoints::RENDERER_METHODS`,
/// the explorer). Everything else is rejected, never guessed: no internal core name (`db:`, `os:`, `runtime:`, ...)
/// is reachable from the renderer.
#[tauri::command]
async fn ipc_invoke(
    app: AppHandle,
    webview: tauri::Webview,
    core: State<'_, Arc<Core>>,
    native: State<'_, Arc<native::Native>>,
    routes: State<'_, Arc<routes::Routes>>,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    let first = args.first().cloned().unwrap_or(Value::Null);
    if std::env::var_os("SPIKE_TRACE").is_some() {
        eprintln!("[ipc] {channel}");
    }
    match channel.as_str() {
        "spike:ping" => return Ok(json!({ "pong": first })),
        "spike:emit" => {
            shell::emit_to_app_windows(&app, "spike:event", json!({ "hello": "from rust" }))
                .map_err(|e| e.to_string())?;
            return Ok(Value::Null);
        }
        "app:open-chat-window" => {
            let text = |key: &str| first.get(key).and_then(Value::as_str).map(str::to_owned);
            let (Some(server), Some(agent)) = (text("serverId"), text("agentId")) else {
                return Err("open-chat-window needs serverId and agentId".into());
            };
            return shell::open_chat_window(&app, &server, &agent).map(|()| Value::Null).map_err(|e| e.to_string());
        }
        "app:get-chat-windows" => return Ok(Value::Array(shell::chat_window_targets(&app))),
        "shell:take-pending-deep-links" => {
            return Ok(json!(app.state::<shell::DeepLinks>().take()));
        }
        _ => {}
    }
    // The island, dock and Picture in Picture channels (off unless CODEBOT_TAURI_OVERLAYS=1).
    if overlays::handles(&channel) {
        return overlays::call(&app, webview.label(), &channel, &args).await;
    }
    if native::handles(&channel) {
        return native::call(&app, &native, &channel, &args).await;
    }
    if routes::handles(&channel) {
        return routes.call(&ShellEffects { app: &app, core: &core }, &channel, &args).await;
    }
    if core.has_method(&channel) {
        velm::check_caller(&channel, webview.label())?;
        return core.request(&channel, first).await.map_err(|e| e.message);
    }
    Err(format!("channel not implemented in the Rust shell: {channel}"))
}

/// The effects of `routes.rs` in the running shell: the in-process core (every method, internal ones included) and
/// the system opener.
struct ShellEffects<'a> {
    app: &'a AppHandle,
    core: &'a Arc<Core>,
}

impl routes::Effects for ShellEffects<'_> {
    async fn core(&self, method: &str, params: Value) -> Result<Value, String> {
        self.core.request(method, params).await.map_err(|e| e.message)
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        use tauri_plugin_opener::OpenerExt;
        self.app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
    }
}

/// The app data folder: `CODEBOT_USER_DATA` (set by the caller, or by `migration::choose_user_data` from
/// `--user-data-dir` or the Electron folder; the core reads the same), else the shell's own app data folder.
fn user_data_dir(app: &AppHandle) -> PathBuf {
    match std::env::var_os("CODEBOT_USER_DATA").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("codebot-tauri-shell")),
    }
}

/// `velm:save-file` (`velm_save.rs`): the bytes of a Velm export are the raw body of the request, the file name and the
/// MIME type are headers (the shim in `web/src/electron-shim.ts` sends them so). Only the main window, only while Velm
/// is on; the bytes go only to the path the user picks in the save panel. Answers `{saved}`.
#[tauri::command]
async fn velm_save_file(
    app: AppHandle,
    webview: tauri::Webview,
    core: State<'_, Arc<Core>>,
    request: tauri::ipc::Request<'_>,
) -> Result<Value, String> {
    velm::check_caller(velm_save::CHANNEL, webview.label())?;
    velm_save::require_velm(&core.velm_snapshot())?;
    let file = velm_save::parse(request.headers(), request.body())?;
    let downloads = app.path().download_dir().ok();
    let choose = |panel: dialogs::FileRequest| async move { Ok(dialogs::save(&app, &panel).await?.map(PathBuf::from)) };
    let saved = velm_save::save(&file, downloads, choose, velm_save::write_from_command).await?;
    Ok(json!({ "saved": saved }))
}

/// Renderer reports probe results / first paint. Writes JSON next to `SPIKE_REPORT_DIR` when set.
#[tauri::command]
fn spike_report(kind: String, data: String) -> Result<Value, String> {
    let since_start_ms = STARTED.get().map_or(0, |t| t.elapsed().as_millis());
    eprintln!("[spike] {kind} at +{since_start_ms} ms: {} bytes", data.len());
    if let Ok(dir) = std::env::var("SPIKE_REPORT_DIR") {
        let path = PathBuf::from(dir).join(format!("{kind}.json"));
        let body = format!("{{\"since_process_start_ms\":{since_start_ms},\"data\":{data}}}");
        std::fs::write(path, body).map_err(|e| e.to_string())?;
    }
    if kind == "first-paint" && std::env::var("SPIKE_EXIT_AFTER_REPORT").is_ok() {
        std::process::exit(0);
    }
    Ok(json!({ "since_process_start_ms": since_start_ms }))
}

/// The start of the app after the first-run migration (`migration::before_start`): the core, the app state, deep
/// links, the tray, the main window and the overlay windows.
fn start(handle: &AppHandle) -> tauri::Result<()> {
    let events = handle.clone();
    // Only app events of the core reach the renderer (`core::renderer_events`); internal ones stay here. They
    // go to the main and chat windows (`velm:` events to the main window only), never to an overlay window.
    let core = Core::start(
        core::services_config(),
        core::renderer_events(move |channel, value| {
            let _ = if velm::main_window_only(&channel) {
                shell::emit_to_main_window(&events, &channel, value)
            } else {
                shell::emit_to_app_windows(&events, &channel, value)
            };
        }),
    );
    // Velm (off unless CODEBOT_VELM=1): the app's folders before the renderer can call `velm:*`.
    let resources = handle.path().resource_dir().ok();
    if let Err(error) = core.configure_velm(velm::configure(user_data_dir(handle), resources, cfg!(debug_assertions))) {
        tracing::warn!(%error, "velm: the app's folders were refused; the host keeps its defaults");
    }
    handle.manage(core);
    handle.manage(velm::ExitGate::default());
    handle.manage(native::Native::new(handle));
    handle.manage(Arc::new(routes::Routes::new(user_data_dir(handle), std::env::consts::OS)));
    // macOS gets the scheme from the bundle (tauri.conf.json plugins.deep-link); Windows and Linux register it
    // at run time. Debug runs register too so `codebot://` links reach `cargo run`.
    #[cfg(any(target_os = "linux", windows))]
    {
        use tauri_plugin_deep_link::DeepLinkExt;
        let _ = handle.deep_link().register_all();
    }
    {
        use tauri_plugin_deep_link::DeepLinkExt;
        let links = handle.clone();
        handle
            .deep_link()
            .on_open_url(move |event| shell::accept_deep_links(&links, event.urls().iter().map(ToString::to_string)));
        if let Ok(Some(urls)) = handle.deep_link().get_current() {
            shell::accept_deep_links(handle, urls.iter().map(ToString::to_string));
        }
    }
    // Test mode (`CODEBOT_SHELL_TEST`, `shell::test_mode`): no tray icon, hidden windows (Dock icon: below).
    shell::accept_deep_links(handle, std::env::args().skip(1));
    if !shell::test_mode() {
        shell::install_tray(handle)?;
    }
    shell::open_main_window(handle)?;
    // The overlay windows (off unless CODEBOT_TAURI_OVERLAYS=1).
    overlays::setup(handle, user_data_dir(handle));
    // Test hook (debug measurements and screenshots): run a script file in the main window after a delay. In
    // the test mode the main window runs it when its page has finished loading (`shell::open_main_window`).
    if let Some(path) = std::env::var_os("SPIKE_EVAL_FILE").filter(|_| !shell::test_mode()) {
        let target = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(8));
            if let Some(window) = target.get_webview_window(shell::MAIN_LABEL) {
                shell::run_eval_file(&window, std::path::Path::new(&path));
            }
        });
    }
    Ok(())
}

/// The log of the shell and its in-process core on stderr. Filter: `CODEBOT_SHELL_LOG` (`RUST_LOG` syntax), default
/// `info`.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("CODEBOT_SHELL_LOG").unwrap_or_else(|_| "info".into());
    let _ = tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(filter).try_init();
}

fn main() {
    // First, while the process has one thread: the data folder (it can go into the environment).
    let chosen = migration::choose_user_data();
    init_logging();
    let _ = STARTED.set(Instant::now());
    // Linux only, before GTK starts: XWayland for the windows above other apps (overlays).
    overlays::before_start(std::env::var_os("CODEBOT_USER_DATA").map(PathBuf::from));
    let mut builder = tauri::Builder::default();
    // Test mode (`CODEBOT_SHELL_TEST`, see `shell::test_mode`): the start does not take the focus from the app the user
    // works in (tao `launched()` calls `activateIgnoringOtherApps` with this value).
    #[cfg(target_os = "macos")]
    if shell::test_mode() {
        builder = builder.activate_ignoring_other_apps(false);
    }
    // Single instance must be the first plugin. A second launch (or a codebot:// click on Windows/Linux, which
    // starts a new process) hands its arguments to the running one, which shows the main window.
    builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
        shell::accept_deep_links(app, argv);
        if shell::started(app) {
            let _ = shell::open_main_window(app);
        } else {
            migration::present_progress(app);
        }
    }));
    builder = builder.plugin(tauri_plugin_deep_link::init());
    builder = builder.plugin(tauri_plugin_dialog::init());
    builder = builder.plugin(tauri_plugin_opener::init());
    // A dock window whose web content process ended reopens (Electron `render-process-gone`).
    #[cfg(target_os = "macos")]
    {
        builder = builder.on_web_content_process_terminate(overlays::renderer_gone);
    }
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut app = builder
        .on_window_event(drops::on_window_event)
        .setup(move |app| {
            let handle = app.handle().clone();
            // Deep links that come while the first-run migration runs wait here for the renderer.
            app.manage(shell::DeepLinks::default());
            app.manage(drops::LastDrops::default());
            if let Some((dir, source)) = &chosen {
                tracing::info!(?dir, ?source, "app data folder");
            }
            // The first-run migration from the Electron app (off unless CODEBOT_TAURI_MIGRATE=1) runs before the core
            // opens the data folder; `start` runs after it.
            migration::before_start(&handle, user_data_dir(&handle), start)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc_invoke,
            velm_save_file,
            spike_report,
            test_render::shell_test_snapshot,
            drops::shell_drop_path_kinds,
            color_pick::shell_pick_color,
            migration::migration_renderer_backdrop,
            migration::migration_renderer_seeded
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Tauri shell");
    // Test mode: no Dock icon from the first moment. Set before `run`, so the event loop has it when macOS finishes
    // launching the app; `setup` runs later (at `RunEvent::Ready`), after the default Regular policy is applied.
    #[cfg(target_os = "macos")]
    if shell::test_mode() {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
        app.set_dock_visibility(false);
    }
    app.run(|handle, event| match event {
        // While velmd runs, the first exit waits for its ordered stop: the Velm page pushes its edits first (it
        // answers the flush while its window is still there), then velmd stops; then the app exits for real.
        tauri::RunEvent::ExitRequested { code, api, .. } => {
            let (Some(core), Some(gate)) = (handle.try_state::<Arc<Core>>(), handle.try_state::<velm::ExitGate>()) else {
                return;
            };
            if gate.hold(core.velm_active(), code) {
                api.prevent_exit();
                let core = Arc::clone(core.inner());
                let handle = handle.clone();
                let flush = handle.get_webview_window(shell::MAIN_LABEL).is_some();
                tauri::async_runtime::spawn(async move {
                    core.stop_velm(flush).await;
                    handle.exit(code.unwrap_or(0));
                });
            }
        }
        tauri::RunEvent::Exit => {
            // Close the overlay windows first, so none reopens while the app quits.
            overlays::shutdown(handle);
            if let Some(core) = handle.try_state::<Arc<Core>>() {
                core.shutdown();
            }
        }
        _ => {}
    });
}
