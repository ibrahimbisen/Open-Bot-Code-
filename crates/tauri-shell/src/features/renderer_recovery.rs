//! The windows whose web content process stopped: port of the `render-process-gone` handlers of
//! `src/main/main-window.ts`.
//!
//! - The main window loads the app again (`?restarted=1`), at most 3 times in 60 s (`RENDERER_RELOAD_MAX`,
//!   `RENDERER_RELOAD_WINDOW_MS`). After that it asks (`askAfterRendererStopped`): Reload or Quit. Not during the quit
//!   or the first load, and only for a stop that a reload can repair (`RELOADABLE_RENDERER_EXITS`). A hidden window
//!   asks when it is shown again.
//! - A chat window closes (`window.destroy()`).
//!
//! The stop comes from the platform: macOS `webViewWebContentProcessDidTerminate:` (the builder's
//! `on_web_content_process_terminate` in `main.rs`, no reason: a crash, a kill or the memory limit), Windows
//! WebView2 `ProcessFailed` (kind "render process exited", with its reason), Linux WebKitGTK `web-process-terminated`
//! (with its reason).
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, WebviewWindow};

use crate::shell;

use super::text;

/// `RENDERER_RELOAD_MAX`.
pub const RELOAD_MAX: usize = 3;
/// `RENDERER_RELOAD_WINDOW_MS`.
pub const RELOAD_WINDOW: Duration = Duration::from_millis(60_000);
/// `RESTARTED_RENDERER_QUERY`.
pub const RESTARTED_QUERY: &str = "restarted";

/// `RenderProcessGoneDetails.reason` of the platform's stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Crashed,
    Oom,
    Killed,
    AbnormalExit,
    LaunchFailed,
    Other,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Crashed => "crashed",
            Self::Oom => "oom",
            Self::Killed => "killed",
            Self::AbnormalExit => "abnormal-exit",
            Self::LaunchFailed => "launch-failed",
            Self::Other => "other",
        }
    }

    /// `RELOADABLE_RENDERER_EXITS`.
    pub fn reloadable(self) -> bool {
        matches!(self, Self::Crashed | Self::Oom | Self::Killed | Self::AbnormalExit)
    }
}

/// What a stop of the main page does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Ignore,
    Reload,
    Ask,
}

/// The state of `createMainWindowController` for the stops.
#[derive(Debug, Default)]
pub struct State {
    reloads: Vec<Instant>,
    first_load_pending: bool,
    crashed: bool,
    dialog_open: bool,
    ask_when_shown: bool,
}

impl State {
    /// A main window was made: its first load is pending (`firstLoadPending`).
    pub fn window_made(&mut self) {
        self.first_load_pending = true;
        self.crashed = false;
        self.ask_when_shown = false;
    }

    /// The main page started a load: it is no longer stopped (`isCrashed()`).
    pub fn load_started(&mut self) {
        self.crashed = false;
        self.ask_when_shown = false;
    }

    pub fn load_finished(&mut self) {
        self.first_load_pending = false;
    }

    /// The `render-process-gone` handler.
    pub fn gone(&mut self, now: Instant, quitting: bool, reason: Reason) -> Step {
        self.crashed = true;
        self.reloads.retain(|time| now.saturating_duration_since(*time) < RELOAD_WINDOW);
        if quitting || self.first_load_pending || !reason.reloadable() {
            return Step::Ignore;
        }
        if self.reloads.len() >= RELOAD_MAX {
            return Step::Ask;
        }
        self.reloads.push(now);
        Step::Reload
    }

    /// The guard of `askAfterRendererStopped`: true when the dialog may open now. A hidden window asks when shown.
    pub fn may_ask(&mut self, visible: bool) -> bool {
        if self.dialog_open || !self.crashed {
            return false;
        }
        if !visible {
            self.ask_when_shown = true;
            return false;
        }
        self.ask_when_shown = false;
        self.dialog_open = true;
        true
    }

    /// The answer of the dialog: true when the page loads again (Reload). Quit keeps the count.
    pub fn answered(&mut self, reload: bool) {
        self.dialog_open = false;
        if reload {
            self.reloads.clear();
        }
    }

    /// The window is shown: true when it must ask now.
    pub fn shown(&mut self) -> bool {
        std::mem::take(&mut self.ask_when_shown)
    }
}

/// The app state of this module.
#[derive(Default)]
pub struct Recovery(Mutex<State>);

fn with_state<T>(app: &AppHandle, run: impl FnOnce(&mut State) -> T) -> Option<T> {
    let recovery = app.try_state::<Recovery>()?;
    let mut state = recovery.0.lock().unwrap_or_else(|e| e.into_inner());
    Some(run(&mut state))
}

/// A main window was made (and, off macOS, the stops of each app window are followed).
pub fn window_made(window: &WebviewWindow) {
    if window.label() == shell::MAIN_LABEL {
        with_state(window.app_handle(), State::window_made);
    }
    watch(window);
}

/// `Builder::on_page_load` of the main page.
pub fn page_load(app: &AppHandle, started: bool) {
    with_state(app, |state| if started { state.load_started() } else { state.load_finished() });
}

/// The main window was shown or got the focus (the `show` event).
pub fn shown(app: &AppHandle) {
    if with_state(app, State::shown) == Some(true) {
        ask(app);
    }
}

/// The web content process of the window `label` stopped.
pub fn gone(app: &AppHandle, label: &str, reason: Reason) {
    if label == super::start_recovery::LABEL {
        super::start_recovery::renderer_gone(app, reason.name());
        return;
    }
    if label.starts_with(shell::CHAT_PREFIX) {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.destroy();
        }
        return;
    }
    if label != shell::MAIN_LABEL {
        return;
    }
    tracing::warn!(reason = reason.name(), "The main window renderer stopped.");
    let quitting = super::lifecycle::quitting(app);
    match with_state(app, |state| state.gone(Instant::now(), quitting, reason)) {
        Some(Step::Reload) => reload(app),
        Some(Step::Ask) => ask(app),
        Some(Step::Ignore) | None => {}
    }
}

/// `reloadStoppedRenderer`: the app page again with `restarted=1` (as `loadRenderer(window, { restarted: true })`), after
/// the current event.
fn reload(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(shell::MAIN_LABEL) else { return };
        let loaded = window.url().map(|url| restarted_url(url, &shell::render_mode())).and_then(|url| window.navigate(url));
        if let Err(error) = loaded.or_else(|_| window.reload()) {
            tracing::error!(%error, "Could not reload the main window after its renderer stopped");
        }
    });
}

/// `appRendererUrl` with `restarted=1`: the app page of the window's origin, no route.
pub fn restarted_url(mut url: url::Url, mode: &str) -> url::Url {
    url.set_path("/index.html");
    url.set_fragment(None);
    url.query_pairs_mut().clear().append_pair("mode", mode).append_pair(RESTARTED_QUERY, "1");
    url
}

/// `askAfterRendererStopped`: a warning with Reload (default, and the answer of Escape) and Quit.
fn ask(app: &AppHandle) {
    let Some(window) = app.get_webview_window(shell::MAIN_LABEL) else { return };
    let visible = window.is_visible().unwrap_or(false);
    if with_state(app, |state| state.may_ask(visible)) != Some(true) {
        return;
    }
    let handle = app.clone();
    let buttons = [text::RENDERER_STOPPED_RELOAD, text::QUIT_CONFIRM];
    super::lifecycle::ask(
        app,
        tauri_plugin_dialog::MessageDialogKind::Warning,
        Some(&window),
        text::RENDERER_STOPPED_TITLE,
        text::RENDERER_STOPPED_BODY,
        &buttons,
        0,
        move |response| {
            let quit = response == 1;
            with_state(&handle, |state| state.answered(!quit));
            if handle.get_webview_window(shell::MAIN_LABEL).is_none() || super::lifecycle::quitting(&handle) {
                return;
            }
            if quit {
                super::lifecycle::quit(&handle, "renderer_stopped");
            } else {
                reload(&handle);
            }
        },
    );
}

/// macOS: the builder's `on_web_content_process_terminate` brings the stops (`main.rs`).
#[cfg(target_os = "macos")]
fn watch(_window: &WebviewWindow) {}

/// Windows: WebView2 `ProcessFailed` of the main frame's process.
#[cfg(windows)]
#[allow(unsafe_code)]
fn watch(window: &WebviewWindow) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_REASON, ICoreWebView2ProcessFailedEventArgs2,
    };
    use windows_core::Interface;
    let (app, label) = (window.app_handle().clone(), window.label().to_owned());
    let _ = window.with_webview(move |platform| unsafe {
        let Ok(core) = platform.controller().CoreWebView2() else { return };
        let handler = webview2_com::ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind)?;
            if kind != COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                return Ok(());
            }
            let reason = args.cast::<ICoreWebView2ProcessFailedEventArgs2>().ok().and_then(|args| {
                let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                args.Reason(&mut reason).ok().map(|()| reason.0)
            });
            gone(&app, &label, windows_reason(reason));
            Ok(())
        }));
        let mut token = 0i64;
        if let Err(error) = core.add_ProcessFailed(&handler, &mut token) {
            tracing::warn!(%error, "the stops of the web content process are not followed");
        }
    });
}

/// `COREWEBVIEW2_PROCESS_FAILED_REASON` (no reason on an old WebView2: a crash).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_reason(reason: Option<i32>) -> Reason {
    match reason {
        // UNEXPECTED
        Some(0) => Reason::AbnormalExit,
        // UNRESPONSIVE, TERMINATED
        Some(1 | 2) => Reason::Killed,
        // CRASHED
        Some(3) | None => Reason::Crashed,
        // LAUNCH_FAILED
        Some(4) => Reason::LaunchFailed,
        // OUT_OF_MEMORY
        Some(5) => Reason::Oom,
        // PROFILE_DELETED and later ones
        Some(_) => Reason::Other,
    }
}

/// Linux: WebKitGTK `web-process-terminated`.
#[cfg(target_os = "linux")]
fn watch(window: &WebviewWindow) {
    use webkit2gtk::{WebProcessTerminationReason, WebViewExt};
    let (app, label) = (window.app_handle().clone(), window.label().to_owned());
    let _ = window.with_webview(move |platform| {
        platform.inner().connect_web_process_terminated(move |_, reason| {
            let reason = match reason {
                WebProcessTerminationReason::Crashed => Reason::Crashed,
                WebProcessTerminationReason::ExceededMemoryLimit => Reason::Oom,
                WebProcessTerminationReason::TerminatedByApi => Reason::Killed,
                _ => Reason::Other,
            };
            gone(&app, &label, reason);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_page_reloads_three_times_a_minute_then_asks() {
        let mut state = State::default();
        let start = Instant::now();
        state.window_made();
        assert_eq!(state.gone(start, false, Reason::Crashed), Step::Ignore, "first load");
        state.load_started();
        state.load_finished();
        for second in 0..3 {
            assert_eq!(state.gone(start + Duration::from_secs(second), false, Reason::Oom), Step::Reload);
        }
        assert_eq!(state.gone(start + Duration::from_secs(10), false, Reason::Crashed), Step::Ask);
        assert!(!state.may_ask(false), "hidden: later");
        assert!(state.shown());
        assert!(!state.shown());
        assert!(state.may_ask(true));
        assert!(!state.may_ask(true), "one dialog");
        state.answered(true);
        assert_eq!(state.gone(start + Duration::from_secs(11), false, Reason::Killed), Step::Reload);
        assert_eq!(state.gone(start + Duration::from_secs(70), true, Reason::Crashed), Step::Ignore, "quitting");
        assert_eq!(state.gone(start + Duration::from_secs(70), false, Reason::LaunchFailed), Step::Ignore);
        state.load_started();
        assert!(!state.may_ask(true), "no longer stopped");
        // Old reloads leave the 60 s window.
        let mut state = State::default();
        for second in [0, 1, 2] {
            assert_eq!(state.gone(start + Duration::from_secs(second), false, Reason::Crashed), Step::Reload);
        }
        assert_eq!(state.gone(start + Duration::from_secs(61), false, Reason::Crashed), Step::Reload);
    }

    #[test]
    fn the_reasons_and_the_url_follow_electron() {
        assert_eq!(windows_reason(Some(3)), Reason::Crashed);
        assert_eq!(windows_reason(Some(5)), Reason::Oom);
        assert_eq!(windows_reason(Some(4)), Reason::LaunchFailed);
        assert!(!windows_reason(Some(6)).reloadable());
        assert!(windows_reason(None).reloadable());
        let url = url::Url::parse("tauri://localhost/threads/7?mode=real&x=1#top").unwrap();
        assert_eq!(restarted_url(url, "real").as_str(), "tauri://localhost/index.html?mode=real&restarted=1");
        let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/main-window.ts")).unwrap();
        assert!(source.contains("const RENDERER_RELOAD_MAX = 3;"));
        assert!(source.contains("const RENDERER_RELOAD_WINDOW_MS = 60_000;"));
        assert!(source.contains("const RESTARTED_RENDERER_QUERY = \"restarted\";"));
        assert!(source.contains("  \"crashed\",\n  \"oom\",\n  \"killed\",\n  \"abnormal-exit\",\n]);"));
        assert!(source.contains("buttons: [translate(\"window.rendererStoppedReload\"), translate(\"menu.quitConfirm\")],"));
    }
}
