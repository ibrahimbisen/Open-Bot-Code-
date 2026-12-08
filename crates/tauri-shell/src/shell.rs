//! Shell-side OS pieces that the `codebot-os` crate leaves to the windowing shell: windows (main, chat), tray,
//! deep links (`codebot://`, the scheme the Electron app registers) and single instance.
//! Sizes and options mirror `src/main/main-window.ts` (main 1200x820 min 960x640; chat 560x760 min 380x480; macOS
//! hidden title bar with the traffic lights inset 12,13 from `window-buttons.ts`).
use std::sync::Mutex;

use serde_json::{Value, json};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const DEEP_LINK_SCHEME: &str = "codebot";
pub const MAIN_LABEL: &str = "main";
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

/// The renderer entry mode (`SPIKE_MODE`): chat windows load the same mode as the main window.
pub fn render_mode() -> String {
    std::env::var("SPIKE_MODE").unwrap_or_else(|_| "mock".into())
}

fn builder<'a>(app: &'a AppHandle, label: &str, query: &str) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let url = WebviewUrl::App(format!("index.html?mode={}{query}", render_mode()).into());
    let builder = WebviewWindowBuilder::new(app, label, url);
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
    builder(app, MAIN_LABEL, "").title("OpenBot Code").inner_size(1200.0, 820.0).min_inner_size(960.0, 640.0).build()
}

fn present(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// Same key rule as `chatWindowKey` in main-window.ts: one window per server and agent. Returns the window label.
pub fn chat_label(server_id: &str, agent_id: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
    format!("chat-{}-{}", clean(server_id), clean(agent_id))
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
    builder(app, &label, &query).title("OpenBot Code").inner_size(560.0, 760.0).min_inner_size(380.0, 480.0).build()?;
    announce_chat_windows(app);
    let handle = app.clone();
    if let Some(window) = app.get_webview_window(&label) {
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                announce_chat_windows(&handle);
            }
        });
    }
    Ok(())
}

/// `[{serverId, agentId}]` of the open chat windows (read back from their URLs).
pub fn chat_window_targets(app: &AppHandle) -> Vec<Value> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with("chat-"))
        .filter_map(|(_, window)| {
            let url = window.url().ok()?;
            let get = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
            Some(json!({ "serverId": get("server")?, "agentId": get("agent")? }))
        })
        .collect()
}

/// Tells the main window which chat windows exist (event `app:chat-windows`, like `announceChatWindows`).
pub fn announce_chat_windows(app: &AppHandle) {
    let targets = chat_window_targets(app);
    let _ = app.emit("codebot://ipc", json!({ "channel": "app:chat-windows", "value": targets }));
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
        for url in &links {
            let _ = app.emit("codebot://ipc", json!({ "channel": "shell:deep-link", "value": { "url": url } }));
        }
    }
    let _ = open_main_window(app);
}
