//! The app's identity for desktop notifications (Electron's `Notification` belongs to the app).
//!
//! The core shows notifications in this process (`os:notify.show`, notify-rust; `routes.rs`: the test and welcome
//! notifications). On macOS notify-rust posts them for `com.apple.Finder` unless the application is set: then the
//! banner shows Finder's name and icon, and a click opens Finder. In a packaged app bundle the shell sets the app's
//! bundle identifier first, so the banner is the app's and a click brings the app forward, as in Electron.
//!
//! Not here yet (no producer in the Tauri app): the notifications with a click target (`notifications:opened-event`
//! for agent replies, requests and threads; `notifications:workflow-opened-event` for routines; machine alerts that
//! show the main window) and the retained set (`showRetainedNotification`, 50). They come with the agent, workflow
//! and machine services: the click then runs `lifecycle::show_main_window` and sends the event to the main window.

/// `setApplication` for the notifications of this process (macOS, packaged app bundle only; once, before any
/// notification). Windows: `app.setAppUserModelId` (`WINDOWS_APP_USER_MODEL_ID`: the taskbar group, the toasts and the
/// login item's name).
pub fn setup(app: &tauri::AppHandle) {
    #[cfg(windows)]
    {
        let id = windows_app_user_model_id(super::packaged());
        set_app_user_model_id(id);
        // Each toast of the core names the same id (notify-rust shows a toast as Windows PowerShell without it).
        codebot_os::notify::set_windows_app_id(id);
    }
    #[cfg(target_os = "macos")]
    if super::packaged() && in_app_bundle(std::env::current_exe().ok().as_deref()) {
        let identifier = app.config().identifier.clone();
        if let Err(error) = notify_rust::set_application(&identifier) {
            tracing::warn!(%error, "the notifications keep the default application");
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// `WINDOWS_APP_USER_MODEL_ID` of `src/main/index.ts`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_app_user_model_id(packaged: bool) -> &'static str {
    if packaged { "app.codebot.desktop" } else { "app.codebot.desktop.dev" }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn set_app_user_model_id(id: &str) {
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    if let Err(error) = unsafe { SetCurrentProcessExplicitAppUserModelID(windows::core::PCWSTR(wide.as_ptr())) } {
        tracing::warn!(%error, "the app user model id is not set");
    }
}

/// True when the executable is the one of an app bundle (`*.app/Contents/MacOS/<name>`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn in_app_bundle(executable: Option<&std::path::Path>) -> bool {
    let Some(folder) = executable.and_then(std::path::Path::parent) else { return false };
    folder.ends_with("Contents/MacOS")
        && folder.parent().and_then(std::path::Path::parent).and_then(|bundle| bundle.extension()).is_some_and(|extension| extension == "app")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn only_an_app_bundle_has_an_identity() {
        assert!(in_app_bundle(Some(Path::new("/Applications/OpenBot Code.app/Contents/MacOS/codebot-tauri-shell"))));
        assert!(!in_app_bundle(Some(Path::new("/Users/x/target/debug/codebot-tauri-shell"))));
        assert!(!in_app_bundle(Some(Path::new("/tmp/Contents/MacOS/codebot-tauri-shell"))));
        assert!(!in_app_bundle(None));
        let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/desktop-notifications.ts")).unwrap();
        assert!(source.contains("export const RETAINED_NOTIFICATION_LIMIT = 50;"));
        let index = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/index.ts")).unwrap();
        assert!(index.contains(&format!(
            "const WINDOWS_APP_USER_MODEL_ID = app.isPackaged ? \"{}\" : \"{}\";",
            windows_app_user_model_id(true),
            windows_app_user_model_id(false)
        )));
    }
}
