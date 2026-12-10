//! Shell-side OS pieces that the `codebot-os` crate leaves to the windowing shell: windows (main, chat), tray,
//! deep links (`codebot://`, the scheme the Electron app registers) and single instance.
//! Sizes and options mirror `src/main/main-window.ts` (main 1200x820 min 960x640; chat 560x760 min 380x480; macOS
//! hidden title bar with the traffic lights inset 12,13 from `window-buttons.ts`).
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, EventTarget, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const DEEP_LINK_SCHEME: &str = "codebot";
pub const MAIN_LABEL: &str = "main";
/// The start of every chat window's label ([`chat_label`]).
pub const CHAT_PREFIX: &str = "chat-";
/// The Tauri event that carries the app's IPC events (`{channel, value}`; `ipcRenderer.on` in `web/src/electron-shim.ts`).
pub const IPC_EVENT: &str = "codebot://ipc";
const TRAY_ICON: &[u8] = include_bytes!("../icons/icon.png");

/// Links that arrived before the renderer was ready (cold start from a link). The renderer takes them with
/// `shell:take-pending-deep-links`; live links are also emitted as the `shell:deep-link` event.
#[derive(Default)]
pub struct DeepLinks(Mutex<Vec<String>>);

impl DeepLinks {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// The switch of the shell's test mode.
pub const TEST_MODE_ENV: &str = "CODEBOT_SHELL_TEST";

/// Test mode of the end-to-end harness (`CODEBOT_SHELL_TEST=1`, off by default). The shell can then run on a Mac that
/// is in use and not take the focus: every window is made hidden and unfocused, [`present`] does not show or focus a
/// window, no tray icon is made, on macOS the app has no Dock icon and its start does not take the focus from the
/// active app (`main.rs`: `ActivationPolicy::Accessory` and `activate_ignoring_other_apps(false)`, both given to the
/// event loop before it runs), and the `SPIKE_EVAL_FILE` script runs once, when the main page has finished loading
/// (not after a fixed 8 s). The script must wait for the app state that it needs itself. With
/// `CODEBOT_SHELL_TEST_RENDER=1` too, the windows render while nobody sees them, and the harness can take snapshots
/// (`test_render`).
pub fn test_mode() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| test_mode_from(std::env::var(TEST_MODE_ENV).ok().as_deref()))
}

/// The values that turn the test mode on: the true values of the app's other switches (`1`, `true`, `on`, `yes`).
pub fn test_mode_from(value: Option<&str>) -> bool {
    value.is_some_and(|value| ["1", "true", "on", "yes"].contains(&value.trim().to_ascii_lowercase().as_str()))
}

/// The `SPIKE_EVAL_FILE` script of the test mode: given out once, for the first finished load of an app page (not
/// `about:`).
pub struct EvalOnLoad(Mutex<Option<PathBuf>>);

impl EvalOnLoad {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self(Mutex::new(path))
    }

    /// The script to run now, if any.
    pub fn take_for(&self, event: PageLoadEvent, url: &tauri::Url) -> Option<PathBuf> {
        if !matches!(event, PageLoadEvent::Finished) || url.scheme() == "about" {
            return None;
        }
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// Runs the script file in `window` (test hook for measurements, screenshots and the end-to-end harness).
pub fn run_eval_file(window: &WebviewWindow, path: &std::path::Path) {
    match std::fs::read_to_string(path) {
        Ok(code) => {
            if let Err(error) = window.eval(&code) {
                tracing::warn!(%error, "SPIKE_EVAL_FILE did not run");
            }
        }
        Err(error) => tracing::warn!(%error, ?path, "SPIKE_EVAL_FILE cannot be read"),
    }
}

/// The renderer entry mode (`SPIKE_MODE`): chat windows load the same mode as the main window.
pub fn render_mode() -> String {
    std::env::var("SPIKE_MODE").unwrap_or_else(|_| "mock".into())
}

fn builder<'a>(app: &'a AppHandle, label: &str, query: &str) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let url = WebviewUrl::App(format!("index.html?mode={}{query}", render_mode()).into());
    let builder = WebviewWindowBuilder::new(app, label, url);
    // Test mode: never shown and never focused. The rendering test mode (`test_render`) also turns off the background
    // throttling, and puts the window in the window list after `build`, invisible.
    let builder = if test_mode() { builder.visible(false).focused(false) } else { builder };
    let builder = crate::test_render::builder_options(builder);
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(12.0, 13.0));
    builder
}

pub fn open_main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        present(&window);
        return Ok(window);
    }
    let builder = builder(app, MAIN_LABEL, "").title("OpenBot Code").inner_size(1200.0, 820.0).min_inner_size(960.0, 640.0);
    // Test mode: the `SPIKE_EVAL_FILE` script runs when the main page has finished loading.
    let script = std::env::var_os("SPIKE_EVAL_FILE").filter(|_| test_mode()).map(PathBuf::from);
    let builder = match script {
        Some(path) => {
            let pending = EvalOnLoad::new(Some(path));
            builder.on_page_load(move |window, payload| {
                if let Some(path) = pending.take_for(payload.event(), payload.url()) {
                    run_eval_file(&window, &path);
                }
            })
        }
        None => builder,
    };
    // The renderer data of the Electron app, once after the first-run migration (`migration`, off unless
    // CODEBOT_TAURI_MIGRATE=1).
    let builder = match crate::migration::renderer_seed(&crate::user_data_dir(app)) {
        Some(script) => builder.initialization_script(script),
        None => builder,
    };
    let window = builder.build()?;
    crate::test_render::order_in(&window);
    Ok(window)
}

/// True once the app has started (`start` in `main.rs`; the first-run migration runs before it).
pub fn started(app: &AppHandle) -> bool {
    app.try_state::<std::sync::Arc<crate::core::Core>>().is_some()
}

/// Shows and focuses a window, except in the test mode.
fn present(window: &WebviewWindow) {
    if test_mode() {
        return;
    }
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// Same key rule as `chatWindowKey` in main-window.ts: one window per server and agent. Returns the window label.
pub fn chat_label(server_id: &str, agent_id: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
    format!("{CHAT_PREFIX}{}-{}", clean(server_id), clean(agent_id))
}

fn encode(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn open_chat_window(app: &AppHandle, server_id: &str, agent_id: &str) -> tauri::Result<()> {
    let label = chat_label(server_id, agent_id);
    if let Some(window) = app.get_webview_window(&label) {
        present(&window);
        return Ok(());
    }
    let query = format!("&window=chat&server={}&agent={}", encode(server_id), encode(agent_id));
    let window = builder(app, &label, &query)
        .title("OpenBot Code")
        .inner_size(560.0, 760.0)
        .min_inner_size(380.0, 480.0)
        .build()?;
    crate::test_render::order_in(&window);
    announce_chat_windows(app);
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            announce_chat_windows(&handle);
        }
    });
    Ok(())
}

/// `[{serverId, agentId}]` of the open chat windows (read back from their URLs).
pub fn chat_window_targets(app: &AppHandle) -> Vec<Value> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with(CHAT_PREFIX))
        .filter_map(|(_, window)| {
            let url = window.url().ok()?;
            let get = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
            Some(json!({ "serverId": get("server")?, "agentId": get("agent")? }))
        })
        .collect()
}

/// Tells the main window which chat windows exist (event `app:chat-windows`, like `announceChatWindows`, which sends it
/// to the main window only).
pub fn announce_chat_windows(app: &AppHandle) {
    let targets = chat_window_targets(app);
    let _ = emit_to_main_window(app, "app:chat-windows", json!(targets));
}

/// True for the windows that get the app's events: the main window and the chat windows, as Electron's `appWindows()`
/// (`src/main/renderer-forwarders.ts`). The island, dock and Picture in Picture windows get only the events that their
/// controllers send to them (`overlays`, with `emit_to`).
pub fn is_app_window(label: &str) -> bool {
    label == MAIN_LABEL || label.starts_with(CHAT_PREFIX)
}

/// The filter of [`emit_to_app_windows`]. Tauri gives it the target of each listener, not the window: the shim listens
/// with its own webview label (`EventTarget::AnyLabel`), so every labelled target is checked (a filter on
/// `EventTarget::WebviewWindow` alone would reach no shim). A listener without a target (`EventTarget::Any`) gets
/// every event in any case (Tauri's `match_any_or_filter`); the shim never listens so.
pub fn listens_in_app_window(target: &EventTarget) -> bool {
    match target {
        EventTarget::AnyLabel { label }
        | EventTarget::Window { label }
        | EventTarget::Webview { label }
        | EventTarget::WebviewWindow { label } => is_app_window(label),
        _ => false,
    }
}

/// Sends the app event `channel` to the main window and the chat windows ([`is_app_window`]).
pub fn emit_to_app_windows<R: Runtime>(app: &impl Emitter<R>, channel: &str, value: Value) -> tauri::Result<()> {
    app.emit_filter(IPC_EVENT, json!({ "channel": channel, "value": value }), listens_in_app_window)
}

/// Sends the app event `channel` to the main window only.
pub fn emit_to_main_window<R: Runtime>(app: &impl Emitter<R>, channel: &str, value: Value) -> tauri::Result<()> {
    app.emit_to(MAIN_LABEL, IPC_EVENT, json!({ "channel": channel, "value": value }))
}

pub fn install_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "tray-open", "Open OpenBot Code", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &quit])?;
    TrayIconBuilder::with_id("main")
        .icon(tauri::image::Image::from_bytes(TRAY_ICON)?)
        .tooltip("OpenBot Code")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray-open" => {
                let _ = open_main_window(app);
            }
            "tray-quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                let _ = open_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Called with the URLs of a second launch, a deep-link open event, or the first launch arguments.
pub fn accept_deep_links(app: &AppHandle, urls: impl IntoIterator<Item = String>) {
    let prefix = format!("{DEEP_LINK_SCHEME}:");
    let links: Vec<String> = urls.into_iter().filter(|u| u.starts_with(&prefix)).collect();
    if links.is_empty() {
        return;
    }
    if app.get_webview_window(MAIN_LABEL).is_none() {
        // Cold start: nobody listens yet. The renderer takes these once with `shell:take-pending-deep-links`.
        if let Some(store) = app.try_state::<DeepLinks>() {
            store.0.lock().unwrap().extend(links);
        }
    } else {
        // The main window handles links (Electron sends its link events to the main window only).
        for url in &links {
            let _ = emit_to_main_window(app, "shell:deep-link", json!({ "url": url }));
        }
    }
    // While the first-run migration runs, the start opens the main window itself.
    if started(app) {
        let _ = open_main_window(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_mode_is_off_unless_switched_on() {
        assert!(!test_mode_from(None));
        for off in ["", "0", "false", "no", "off", "2"] {
            assert!(!test_mode_from(Some(off)), "{off:?}");
        }
        for on in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(test_mode_from(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn the_test_script_runs_once_when_the_app_page_has_loaded() {
        let page = tauri::Url::parse("tauri://localhost/index.html?mode=mock").unwrap();
        let blank = tauri::Url::parse("about:blank").unwrap();
        let script = PathBuf::from("/tmp/eval.js");
        let hook = EvalOnLoad::new(Some(script.clone()));
        assert_eq!(hook.take_for(PageLoadEvent::Started, &page), None);
        assert_eq!(hook.take_for(PageLoadEvent::Finished, &blank), None);
        assert_eq!(hook.take_for(PageLoadEvent::Finished, &page), Some(script));
        assert_eq!(hook.take_for(PageLoadEvent::Finished, &page), None, "a reload does not run it again");
        assert_eq!(EvalOnLoad::new(None).take_for(PageLoadEvent::Finished, &page), None);
    }

    /// App events go to the main and chat windows only, as Electron's `appWindows()`. Tauri checks the target of each
    /// listener, and the shim listens with its own webview label (`{ target: label }`, `EventTarget::AnyLabel`), so
    /// that target must pass for the main and chat windows and fail for the island, dock and Picture in Picture.
    #[test]
    fn app_events_reach_the_main_and_chat_windows_only() {
        let chat = chat_label("local", "agent 1");
        assert_eq!(chat, "chat-local-agent_1");
        for label in [MAIN_LABEL, chat.as_str()] {
            assert!(is_app_window(label), "{label}");
            for target in [
                EventTarget::AnyLabel { label: label.into() },
                EventTarget::Window { label: label.into() },
                EventTarget::Webview { label: label.into() },
                EventTarget::WebviewWindow { label: label.into() },
            ] {
                assert!(listens_in_app_window(&target), "{target:?}");
            }
        }
        for label in ["island-1-0", "dock-1-0", "pip-1", "mainframe", "chat", ""] {
            assert!(!is_app_window(label), "{label}");
            assert!(!listens_in_app_window(&EventTarget::AnyLabel { label: label.into() }), "{label}");
            assert!(!listens_in_app_window(&EventTarget::WebviewWindow { label: label.into() }), "{label}");
        }
        assert!(!listens_in_app_window(&EventTarget::App));
    }
}
