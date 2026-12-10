//! The shell's effects that the core's channel groups need: what Electron's main process does with `shell`,
//! `clipboard` and `dialog` for a handler (`application-services.ts` passes them to the services as `openLink`,
//! `openExternal`, `clipboard.writeText`, `dialog.showOpenDialog(mainWindow, ...)`). The Tauri shell installs the real
//! effects right after the core starts (`crates/tauri-shell/src/effects.rs`, owner CORE3); until then, and in a core
//! without a shell, every call fails with `error.app.notReady` and changes nothing.
//!
//! In the shell's test mode (`CODEBOT_SHELL_TEST=1`) the shell's effects never open a browser, a dialog or the user's
//! clipboard: see `crates/tauri-shell/src/effects.rs`.
use async_trait::async_trait;
use serde_json::Value;

use crate::ServiceError;

/// The shell's effects. Every method has the not-ready default.
#[async_trait]
pub trait ShellEffects: Send + Sync {
    /// `openLink(url)` (`ExternalLinkOpener.open` of `external-link-opener.ts`): an `http:` or `https:` page opens in
    /// the browser of the user's link preference (`app:set-external-link-preference`), else in the system's default
    /// handler; when the chosen browser does not start, the default one opens the page and the app windows get
    /// `app:external-link-fallback`. The link opener of most services (GitHub, 1Password, cloud sync, messaging, ...).
    async fn open_link(&self, url: &str) -> Result<(), ServiceError> {
        let _ = url;
        Err(ServiceError::not_ready())
    }

    /// `shell.openExternal(url)`: the system's default handler, without the link preference (the company sign-in
    /// page, the HTML browser copies).
    async fn open_external(&self, url: &str) -> Result<(), ServiceError> {
        let _ = url;
        Err(ServiceError::not_ready())
    }

    /// `clipboard.writeText(text)`.
    async fn write_clipboard_text(&self, text: &str) -> Result<(), ServiceError> {
        let _ = text;
        Err(ServiceError::not_ready())
    }

    /// `dialog.showOpenDialog(mainWindow, options)` (the main window is the parent, as the Electron handlers pass
    /// it): `options` with Electron's names (`title`, `defaultPath`, `buttonLabel`, `filters`, `properties`); the
    /// answer is Electron's `{ canceled, filePaths }`. Texts are the caller's (from the i18n catalog).
    async fn show_open_dialog(&self, options: Value) -> Result<Value, ServiceError> {
        let _ = options;
        Err(ServiceError::not_ready())
    }

    /// `dialog.showSaveDialog(mainWindow, options)`: Electron's options (`title`, `defaultPath`, `buttonLabel`,
    /// `filters`, `properties`); the answer is Electron's `{ canceled, filePath }` (no `filePath` when canceled).
    async fn show_save_dialog(&self, options: Value) -> Result<Value, ServiceError> {
        let _ = options;
        Err(ServiceError::not_ready())
    }
}

/// The effects of a core without a shell (and before the shell installs its own): not ready.
pub struct NoShell;

impl ShellEffects for NoShell {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn without_a_shell_every_effect_is_not_ready() {
        assert_eq!(NoShell.open_link("https://example.com").await, Err(ServiceError::not_ready()));
        assert_eq!(NoShell.open_external("https://example.com").await, Err(ServiceError::not_ready()));
        assert_eq!(NoShell.write_clipboard_text("x").await, Err(ServiceError::not_ready()));
        assert_eq!(NoShell.show_open_dialog(json!({})).await, Err(ServiceError::not_ready()));
        assert_eq!(NoShell.show_save_dialog(json!({})).await, Err(ServiceError::not_ready()));
    }
}
