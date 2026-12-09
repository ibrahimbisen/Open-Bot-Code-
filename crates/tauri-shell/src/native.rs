//! Channels that the shell answers itself, before `ipc_invoke` asks the core: the parts of Electron's main process that
//! are about the window system and the OS shell, not about app data.
//!
//! | Channel | What |
//! | --- | --- |
//! | `app:open-url` | Opens an http(s) link in the system browser (`openHttpLink` + `shell.openExternal`). |
//! | `update:*` | The updater (`update.rs`): status, check, download, install, preference. Event `update:event`. |
//! | `shell:dialog.open`, `.save`, `.message` | Native dialogs with Electron's option names (`dialogs.rs`). |
//!
//! Every name is a real channel of `packages/contracts/src/ipc-endpoints.ts` (a test reads that file) or a `shell:` name.
//! The channels of `IPC_ENDPOINTS` that are not here and not in the core stay unanswered ("channel not implemented"),
//! never guessed.
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::dialogs;
use crate::update::{self, Preference, ShellBackend, Updates};

pub const APP_CHANNELS: &[&str] = &["app:open-url"];

pub const UPDATE_CHANNELS: &[&str] = &[
    "update:get-status",
    "update:check",
    "update:download",
    "update:install",
    "update:get-preference",
    "update:set-preference",
    "update:restart-now",
    // Idle and scheduled restarts are not ported: they answer with the unchanged status.
    "update:cancel-scheduled-restart",
    "update:restart-when-idle",
    "update:cancel-idle-restart",
];

pub const DIALOG_CHANNELS: &[&str] = &[
    "shell:dialog.open",
    "shell:dialog.save",
    "shell:dialog.message",
];

/// `INPUT_LIMITS.browserUrl` in packages/contracts/src/input-limits.ts.
const MAX_URL_CHARS: usize = 8_192;

pub fn handles(channel: &str) -> bool {
    APP_CHANNELS
        .iter()
        .chain(UPDATE_CHANNELS)
        .chain(DIALOG_CHANNELS)
        .any(|name| *name == channel)
}

/// Port of `openHttpLink`: only http and https, and the link is opened in its normalized form.
pub fn http_link(text: &str) -> Result<String, String> {
    if text.chars().count() > MAX_URL_CHARS {
        return Err("The URL is too long.".into());
    }
    let parsed = url::Url::parse(text).map_err(|_| "Invalid URL.".to_owned())?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        _ => Err("Only HTTP(S) links can open in the external browser.".into()),
    }
}

pub struct Native {
    updates: Updates<ShellBackend>,
    preference_file: PathBuf,
}

impl Native {
    pub fn new(app: &AppHandle) -> Arc<Self> {
        let preference_file = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("update-preference.json");
        let emitter = app.clone();
        let updates = Updates::new(
            &app.package_info().version.to_string(),
            update::shell_backend(app),
            update::read_preference(&preference_file),
            Box::new(move |status| {
                let _ = emitter.emit(
                    "codebot://ipc",
                    json!({ "channel": "update:event", "value": status }),
                );
            }),
        );
        Arc::new(Self {
            updates,
            preference_file,
        })
    }
}

fn status(native: &Native) -> Result<Value, String> {
    serde_json::to_value(native.updates.status()).map_err(|e| e.to_string())
}

fn object_arg(args: &[Value]) -> Value {
    args.first()
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Runs one native channel. Call only for names that [`handles`] accepts.
pub async fn call(
    app: &AppHandle,
    native: &Native,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    let to_value = |status: update::Status| serde_json::to_value(status).map_err(|e| e.to_string());
    match channel {
        "app:open-url" => {
            let text = args
                .first()
                .and_then(Value::as_str)
                .ok_or("The URL must be text.")?;
            let link = http_link(text)?;
            app.opener()
                .open_url(link, None::<&str>)
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "update:get-status"
        | "update:cancel-scheduled-restart"
        | "update:restart-when-idle"
        | "update:cancel-idle-restart" => status(native),
        "update:check" => to_value(native.updates.check().await),
        "update:download" => to_value(native.updates.download().await),
        "update:install" | "update:restart-now" => to_value(native.updates.install().await),
        "update:get-preference" => {
            serde_json::to_value(native.updates.preference()).map_err(|e| e.to_string())
        }
        "update:set-preference" => {
            let preference: Preference = native.updates.set_preference(&object_arg(args));
            update::write_preference(&native.preference_file, &preference)
                .map_err(|e| e.to_string())?;
            let value = serde_json::to_value(preference).map_err(|e| e.to_string())?;
            let _ = app.emit(
                "codebot://ipc",
                json!({ "channel": "update:preference-event", "value": value }),
            );
            Ok(value)
        }
        "shell:dialog.open" => Ok(dialogs::open_result(
            dialogs::open(app, &dialogs::parse_open(&object_arg(args))).await?,
        )),
        "shell:dialog.save" => Ok(dialogs::save_result(
            dialogs::save(app, &dialogs::parse_save(&object_arg(args))).await?,
        )),
        "shell:dialog.message" => {
            let request = dialogs::parse_message(&object_arg(args))?;
            Ok(dialogs::message_result(
                dialogs::message(app, &request).await?,
            ))
        }
        other => Err(format!("channel not handled by the shell: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_links_open() {
        assert_eq!(
            http_link("https://example.com/a b?x=1#y").unwrap(),
            "https://example.com/a%20b?x=1#y"
        );
        assert_eq!(
            http_link("http://localhost:3000").unwrap(),
            "http://localhost:3000/"
        );
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:a@b.c",
            "codebot://invite/x",
            "ftp://example.com/",
        ] {
            assert_eq!(
                http_link(refused).unwrap_err(),
                "Only HTTP(S) links can open in the external browser.",
                "{refused}"
            );
        }
        assert_eq!(http_link("not a url").unwrap_err(), "Invalid URL.");
        assert_eq!(
            http_link(&format!(
                "https://example.com/{}",
                "a".repeat(MAX_URL_CHARS)
            ))
            .unwrap_err(),
            "The URL is too long."
        );
    }

    #[test]
    fn the_shell_claims_exactly_its_channels() {
        for name in APP_CHANNELS
            .iter()
            .chain(UPDATE_CHANNELS)
            .chain(DIALOG_CHANNELS)
        {
            assert!(handles(name), "{name}");
        }
        for other in [
            "explorer:list",
            "app:get-info",
            "update:unknown",
            "shell:take-pending-deep-links",
            "os:notify.show",
        ] {
            assert!(!handles(other), "{other}");
        }
    }

    #[test]
    fn app_and_update_names_are_real_channels_of_the_contracts() {
        let contracts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/contracts/src/ipc-endpoints.ts"
        ))
        .expect("the contracts file is part of the repository");
        for name in APP_CHANNELS.iter().chain(UPDATE_CHANNELS) {
            assert!(
                contracts.contains(&format!("\"{name}\"")),
                "{name} is not an IPC channel"
            );
        }
    }

    #[test]
    fn the_object_argument_is_forgiving() {
        assert_eq!(object_arg(&[]), json!({}));
        assert_eq!(object_arg(&[json!("text")]), json!({}));
        assert_eq!(object_arg(&[json!({ "a": 1 })]), json!({ "a": 1 }));
    }
}
