//! Desktop notifications through `notify-rust`.
//!
//! What this covers: show a notification (title, body). What still needs the Tauri shell:
//! - click / close / failed callbacks and the retained-notification set (`showRetainedNotification` in
//!   desktop-notifications.ts): notify-rust only reports actions on Linux, and macOS clicks need the app bundle's
//!   UNUserNotificationCenter delegate (tauri-plugin-notification or the shell's own delegate).
//! - the macOS permission prompt (`requestNotificationPermission`): needs the signed bundle identifier.
//! - Windows toast attribution: needs the app's AUMID (installed shortcut), otherwise toasts show as PowerShell.
//! - `Notification.isSupported()`: approximated here by "a notification daemon / platform backend is usable".
//!
//! The pure level filter (`desktopAgentEventLevel`) stays in TypeScript until the agent event types move to Rust.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRequest {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub silent: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("notification failed: {0}")]
    Failed(String),
    #[error("notification title is empty")]
    EmptyTitle,
}

/// Settings deep link per platform, same table as `notificationSettingsUrl` in desktop-notifications.ts.
pub fn notification_settings_url(platform: &str) -> Option<&'static str> {
    match platform {
        "darwin" | "macos" => Some("x-apple.systempreferences:com.apple.Notifications-Settings.extension"),
        "win32" | "windows" => Some("ms-settings:notifications"),
        _ => None,
    }
}

pub fn show(request: &NotificationRequest) -> Result<(), NotifyError> {
    if request.title.trim().is_empty() {
        return Err(NotifyError::EmptyTitle);
    }
    let mut notification = notify_rust::Notification::new();
    notification.summary(&request.title).body(&request.body);
    #[cfg(target_os = "macos")]
    if !request.silent {
        notification.sound_name("default");
    }
    notification.show().map(|_| ()).map_err(|error| NotifyError::Failed(error.to_string()))
}

/// True when this platform has a notification backend. On Linux it asks the daemon, elsewhere it is always true.
pub fn is_supported() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        notify_rust::get_server_information().is_ok()
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_urls_match_ts_table() {
        assert_eq!(notification_settings_url("win32"), Some("ms-settings:notifications"));
        assert!(notification_settings_url("darwin").unwrap().starts_with("x-apple.systempreferences:"));
        assert_eq!(notification_settings_url("linux"), None);
    }

    #[test]
    fn empty_title_is_rejected_without_showing() {
        let request = NotificationRequest { title: "  ".into(), body: "b".into(), silent: true };
        assert!(matches!(show(&request), Err(NotifyError::EmptyTitle)));
    }
}
