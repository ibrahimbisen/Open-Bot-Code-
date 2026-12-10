//! The `update:*` channels for the Tauri shell: the state machine behind `UpdateStatus` and the three renderer calls
//! that matter (check, download, install). It mirrors the core of `src/main/update-service.ts` (phases, error codes,
//! auto download, "checking is not started twice"); idle and scheduled restarts, host-managed updates and the
//! sibling-instance guard are not ported (those channels answer with the unchanged status).
//!
//! The machine is generic over [`Backend`], so every rule is tested with a fake backend. The real backend is
//! `tauri-plugin-updater` (cargo feature `updater`, runtime flag `CODEBOT_TAURI_UPDATER=1`). Without it the status is
//! `unsupported`. Update feed: `CODEBOT_UPDATE_URL` (the same variable as the Electron build, an https folder URL) plus
//! `tauri-latest.json` (see [`feed_endpoint`]).
//!
//! The Tauri updater cannot update an existing Electron install (different manifest and signature, docs/rust-migration/
//! status/p3-tauri.md "Updater plan", decision D6): the first Tauri build is installed by hand or by one last Electron update.
use std::future::Future;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    Installing,
    UpToDate,
    Error,
    Unsupported,
}

impl Phase {
    fn busy(self) -> bool {
        matches!(self, Self::Checking | Self::Downloading | Self::Installing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)] // The names are the wire codes (`check_failed`, ...) of UpdateStatus.
pub enum FailureCode {
    CheckFailed,
    DownloadFailed,
    InstallFailed,
}

/// The shape of `UpdateStatus` in `packages/contracts/src/ipc-app-auth.ts` (fields that this shell fills).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub current_version: String,
    pub available_version: Option<String>,
    pub progress: Option<f64>,
    pub checked_at: Option<String>,
    pub message: Option<String>,
    pub error_code: Option<FailureCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preference {
    pub auto_download: bool,
    pub allow_remote_updates: bool,
    pub auto_install: bool,
}

impl Default for Preference {
    /// Same defaults as `update-preference-store.ts` (`DEFAULT_PREFERENCE`): download in the background, allow remote
    /// updates, ask before installing.
    fn default() -> Self {
        Self {
            auto_download: true,
            allow_remote_updates: true,
            auto_install: false,
        }
    }
}

/// What the machine needs from an updater.
pub trait Backend: Send + Sync + 'static {
    /// The newest version when it is newer than the running one.
    fn check(&self) -> impl Future<Output = Result<Option<String>, String>> + Send;
    /// Downloads the update that `check` found; `progress` gets values from 0 to 1.
    fn download(
        &self,
        progress: &(dyn Fn(f64) + Sync),
    ) -> impl Future<Output = Result<(), String>> + Send;
    /// Installs the downloaded update and restarts the app (does not return when it works).
    fn install(&self) -> impl Future<Output = Result<(), String>> + Send;
}

/// Called with every new status (the shell turns it into the `update:event` event).
pub type Emit = Box<dyn Fn(&Status) + Send + Sync>;

pub struct Updates<B: Backend> {
    backend: Option<B>,
    state: Mutex<Status>,
    preference: Mutex<Preference>,
    emit: Emit,
}

impl<B: Backend> Updates<B> {
    /// `backend` is `None` when this build cannot update (feature off, no feed): the status is `unsupported`.
    pub fn new(
        current_version: &str,
        backend: Option<B>,
        preference: Preference,
        emit: Emit,
    ) -> Self {
        let phase = if backend.is_some() {
            Phase::Idle
        } else {
            Phase::Unsupported
        };
        let status = Status {
            phase,
            current_version: current_version.to_owned(),
            available_version: None,
            progress: None,
            checked_at: None,
            message: (phase == Phase::Unsupported)
                .then(|| "Updates are not set up in this build.".to_owned()),
            error_code: None,
        };
        Self {
            backend,
            state: Mutex::new(status),
            preference: Mutex::new(preference),
            emit,
        }
    }

    pub fn status(&self) -> Status {
        self.state.lock().unwrap().clone()
    }

    pub fn preference(&self) -> Preference {
        *self.preference.lock().unwrap()
    }

    /// Merges the given fields into the preference; returns the new value.
    pub fn set_preference(&self, change: &Value) -> Preference {
        let mut guard = self.preference.lock().unwrap();
        // Borrow through the plain reference: separate fields of the guard cannot be borrowed at once.
        let preference: &mut Preference = &mut guard;
        for (name, field) in [
            ("autoDownload", &mut preference.auto_download),
            ("allowRemoteUpdates", &mut preference.allow_remote_updates),
            ("autoInstall", &mut preference.auto_install),
        ] {
            if let Some(value) = change.get(name).and_then(Value::as_bool) {
                *field = value;
            }
        }
        *preference
    }

    fn update(&self, change: impl FnOnce(&mut Status)) -> Status {
        let status = {
            let mut state = self.state.lock().unwrap();
            change(&mut state);
            state.clone()
        };
        (self.emit)(&status);
        status
    }

    fn fail(&self, code: FailureCode, message: String) -> Status {
        self.update(|status| {
            status.phase = Phase::Error;
            status.progress = None;
            status.error_code = Some(code);
            status.message = Some(message);
        })
    }

    /// Looks for an update. Does nothing while another step runs. With `autoDownload` a found update is downloaded at once.
    pub async fn check(&self) -> Status {
        let Some(backend) = &self.backend else {
            return self.status();
        };
        if self.status().phase.busy() {
            return self.status();
        }
        self.update(|status| {
            status.phase = Phase::Checking;
            status.message = None;
            status.error_code = None;
        });
        match backend.check().await {
            Ok(Some(version)) => {
                self.update(|status| {
                    status.phase = Phase::Available;
                    status.available_version = Some(version);
                    status.checked_at = Some(now_iso());
                });
                if self.preference().auto_download {
                    self.download().await
                } else {
                    self.status()
                }
            }
            Ok(None) => self.update(|status| {
                status.phase = Phase::UpToDate;
                status.available_version = None;
                status.checked_at = Some(now_iso());
            }),
            Err(message) => self.fail(FailureCode::CheckFailed, message),
        }
    }

    /// Downloads the update that `check` found. Only from the `available` phase.
    pub async fn download(&self) -> Status {
        let Some(backend) = &self.backend else {
            return self.status();
        };
        if self.status().phase != Phase::Available {
            return self.status();
        }
        self.update(|status| {
            status.phase = Phase::Downloading;
            status.progress = Some(0.0);
        });
        let report = |fraction: f64| {
            self.update(|status| status.progress = Some(fraction.clamp(0.0, 1.0)));
        };
        match backend.download(&report).await {
            Ok(()) => self.update(|status| {
                status.phase = Phase::Ready;
                status.progress = Some(1.0);
            }),
            Err(message) => self.fail(FailureCode::DownloadFailed, message),
        }
    }

    /// Installs the downloaded update and restarts the app. Only from the `ready` phase.
    pub async fn install(&self) -> Status {
        let Some(backend) = &self.backend else {
            return self.status();
        };
        if self.status().phase != Phase::Ready {
            return self.status();
        }
        self.update(|status| status.phase = Phase::Installing);
        match backend.install().await {
            // A working install restarts the app. If it returns, there is nothing more to show.
            Ok(()) => self.status(),
            Err(message) => self.fail(FailureCode::InstallFailed, message),
        }
    }
}

/// Reads the saved preference. A missing or broken file gives the defaults (the same as a first start).
/// `UPDATE_PREFERENCE_FILE` of `update-preference-store.ts` (in the data folder).
pub const PREFERENCE_FILE: &str = "codebot-update-preference-v1.json";

/// `readUpdatePreference`: the default unless the file has `version: 1` and a boolean `autoDownload`; a field that is
/// not a boolean takes its default.
pub fn read_preference(path: &std::path::Path) -> Preference {
    let defaults = Preference::default();
    let Some(value) = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
        return defaults;
    };
    let (Some(1), Some(auto_download)) = (value.get("version").and_then(Value::as_u64), value.get("autoDownload").and_then(Value::as_bool)) else {
        return defaults;
    };
    Preference {
        auto_download,
        allow_remote_updates: value.get("allowRemoteUpdates").and_then(Value::as_bool).unwrap_or(defaults.allow_remote_updates),
        auto_install: value.get("autoInstall").and_then(Value::as_bool).unwrap_or(defaults.auto_install),
    }
}

/// `writeUpdatePreference`: `{ version: 1, ...preference }` through a temporary file (`writePreferenceFile`).
pub fn write_preference(path: &std::path::Path, preference: &Preference) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut value = serde_json::to_value(preference).map_err(std::io::Error::other)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("version".into(), Value::from(1));
    }
    crate::prefs::write_json_atomically(path, &value)
}

/// The backend this build uses: `tauri-plugin-updater` with the feature `updater`, none without it.
#[cfg(feature = "updater")]
pub type ShellBackend = tauri_backend::TauriBackend;

/// Without the feature there is no backend; this type is never made (`Updates::new` gets `None`).
#[cfg(not(feature = "updater"))]
pub enum ShellBackend {}

#[cfg(not(feature = "updater"))]
impl Backend for ShellBackend {
    async fn check(&self) -> Result<Option<String>, String> {
        match *self {}
    }
    async fn download(&self, _progress: &(dyn Fn(f64) + Sync)) -> Result<(), String> {
        match *self {}
    }
    async fn install(&self) -> Result<(), String> {
        match *self {}
    }
}

/// Starts the updater when this build has it and a public key: `CODEBOT_UPDATER_PUBKEY` at run time, else the key of
/// the build (`CODEBOT_UPDATER_PUBKEY` when it was built, else `plugins.updater.pubkey` of the config, see
/// `tauri.updater.conf.json`). It is on in a packaged app with a key of the build (as `electron-updater` in a packaged
/// app); `CODEBOT_TAURI_UPDATER` turns it on (`1`, `true`, `on`) or off (`0`, `false`, `off`). The feed is read at
/// each check (`features::update_feed`: the Settings URL, `CODEBOT_UPDATE_URL`, then the build's feed), plus
/// `tauri-latest.json`.
#[cfg(feature = "updater")]
pub fn shell_backend(app: &tauri::AppHandle) -> Option<ShellBackend> {
    let config_key = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("pubkey"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let built_in = option_env!("CODEBOT_UPDATER_PUBKEY").map(str::to_owned).or(config_key).filter(|key| !key.trim().is_empty());
    let pubkey = std::env::var("CODEBOT_UPDATER_PUBKEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
        .or_else(|| built_in.clone())?;
    let on = updater_switch(
        std::env::var("CODEBOT_TAURI_UPDATER").ok().as_deref(),
        crate::features::packaged(),
        built_in.is_some(),
    );
    if !on {
        return None;
    }
    app.plugin(
        tauri_plugin_updater::Builder::new()
            .pubkey(pubkey.clone())
            .build(),
    )
    .ok()?;
    Some(tauri_backend::TauriBackend::new(app.clone(), pubkey))
}

/// `CODEBOT_TAURI_UPDATER` when it is a known switch value, else on only in a packaged app with a key of the build.
#[cfg_attr(not(feature = "updater"), allow(dead_code))]
pub fn updater_switch(value: Option<&str>, packaged: bool, built_in_key: bool) -> bool {
    match value.map(|value| value.trim().to_lowercase()).as_deref() {
        Some("1" | "true" | "on") => true,
        Some("0" | "false" | "off") => false,
        _ => packaged && built_in_key,
    }
}

#[cfg(not(feature = "updater"))]
pub fn shell_backend(_app: &tauri::AppHandle) -> Option<ShellBackend> {
    None
}

#[cfg(feature = "updater")]
mod tauri_backend {
    use super::Backend;
    use tauri_plugin_updater::{Update, UpdaterExt};
    use tokio::sync::Mutex;

    /// `tauri-plugin-updater`: checks the feed, downloads (the signature is checked by the plugin) and installs.
    pub struct TauriBackend {
        app: tauri::AppHandle,
        pubkey: String,
        found: Mutex<Option<Update>>,
        bytes: Mutex<Option<Vec<u8>>>,
    }

    impl TauriBackend {
        pub fn new(app: tauri::AppHandle, pubkey: String) -> Self {
            Self {
                app,
                pubkey,
                found: Mutex::new(None),
                bytes: Mutex::new(None),
            }
        }
    }

    impl Backend for TauriBackend {
        async fn check(&self) -> Result<Option<String>, String> {
            let feed = crate::features::update_endpoint(&self.app)
                .ok_or(crate::features::update_feed::NO_SERVER)?;
            let updater = self
                .app
                .updater_builder()
                .endpoints(vec![feed])
                .map_err(|e| e.to_string())?
                .pubkey(self.pubkey.clone())
                .build()
                .map_err(|e| e.to_string())?;
            let update = updater.check().await.map_err(|e| e.to_string())?;
            let version = update.as_ref().map(|update| update.version.clone());
            *self.found.lock().await = update;
            *self.bytes.lock().await = None;
            Ok(version)
        }

        async fn download(&self, progress: &(dyn Fn(f64) + Sync)) -> Result<(), String> {
            let found = self.found.lock().await;
            let update = found.as_ref().ok_or("No update was found.")?;
            let mut received: u64 = 0;
            let bytes = update
                .download(
                    |chunk, total| {
                        received += chunk as u64;
                        if let Some(total) = total.filter(|total| *total > 0) {
                            progress(received as f64 / total as f64);
                        }
                    },
                    || {},
                )
                .await
                .map_err(|e| e.to_string())?;
            *self.bytes.lock().await = Some(bytes);
            Ok(())
        }

        async fn install(&self) -> Result<(), String> {
            let found = self.found.lock().await;
            let bytes = self.bytes.lock().await;
            let (Some(update), Some(bytes)) = (found.as_ref(), bytes.as_ref()) else {
                return Err("The update is not downloaded.".to_owned());
            };
            // `prepareForUpdateInstall`: the quit is for the update (a clean end for the run marker), also when the
            // Windows installer ends this process.
            crate::features::lifecycle::record_exit("update");
            update.install(bytes).map_err(|e| e.to_string())?;
            // macOS and Linux replace the files in place; the new version starts when the app starts again.
            // (On Windows the installer ends this process by itself.)
            self.app.restart()
        }
    }
}

/// The feed of the Tauri updater: the folder URL of `CODEBOT_UPDATE_URL` plus `tauri-latest.json`. Only https folder
/// URLs without credentials, query or fragment are accepted. The updater now takes its feed from
/// `features::update_feed` (the full `validUpdateFeedUrl` rule: Settings URL, environment, build).
#[allow(dead_code)]
pub fn feed_endpoint(folder_url: &str) -> Option<url::Url> {
    let text = folder_url.trim();
    let folder = if text.ends_with('/') {
        text.to_owned()
    } else {
        format!("{text}/")
    };
    let parsed = url::Url::parse(&folder).ok()?;
    let clean = parsed.scheme() == "https"
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none();
    clean
        .then(|| parsed.join("tauri-latest.json").ok())
        .flatten()
}

/// RFC 3339 UTC time with milliseconds, like JavaScript's `toISOString()`.
pub fn iso_from_unix_millis(millis: u64) -> String {
    let seconds = millis / 1000;
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        millis % 1000
    )
}

fn now_iso() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0));
    iso_from_unix_millis(millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Fake {
        newest: Option<String>,
        check_error: Option<String>,
        download_error: Option<String>,
        install_error: Option<String>,
        installs: Arc<AtomicUsize>,
    }

    impl Backend for Fake {
        async fn check(&self) -> Result<Option<String>, String> {
            self.check_error
                .clone()
                .map_or_else(|| Ok(self.newest.clone()), Err)
        }
        async fn download(&self, progress: &(dyn Fn(f64) + Sync)) -> Result<(), String> {
            progress(0.5);
            self.download_error.clone().map_or(Ok(()), Err)
        }
        async fn install(&self) -> Result<(), String> {
            self.installs.fetch_add(1, Ordering::SeqCst);
            self.install_error.clone().map_or(Ok(()), Err)
        }
    }

    fn machine(fake: Fake, auto_download: bool) -> (Updates<Fake>, Arc<Mutex<Vec<Phase>>>) {
        let seen: Arc<Mutex<Vec<Phase>>> = Arc::default();
        let log = seen.clone();
        let preference = Preference {
            auto_download,
            ..Preference::default()
        };
        let updates = Updates::new(
            "1.0.0",
            Some(fake),
            preference,
            Box::new(move |status| log.lock().unwrap().push(status.phase)),
        );
        (updates, seen)
    }

    #[tokio::test]
    async fn without_a_backend_the_status_is_unsupported() {
        let updates: Updates<Fake> =
            Updates::new("1.0.0", None, Preference::default(), Box::new(|_| {}));
        assert_eq!(updates.status().phase, Phase::Unsupported);
        assert_eq!(updates.check().await.phase, Phase::Unsupported);
        let json = serde_json::to_value(updates.status()).unwrap();
        assert_eq!(json["phase"], "unsupported");
        assert_eq!(json["currentVersion"], "1.0.0");
        assert_eq!(json["availableVersion"], Value::Null);
    }

    #[tokio::test]
    async fn a_new_version_is_found_downloaded_and_ready() {
        let (updates, seen) = machine(
            Fake {
                newest: Some("1.1.0".into()),
                ..Fake::default()
            },
            true,
        );
        let status = updates.check().await;
        assert_eq!(status.phase, Phase::Ready);
        assert_eq!(status.available_version.as_deref(), Some("1.1.0"));
        assert_eq!(status.progress, Some(1.0));
        assert!(
            status
                .checked_at
                .as_deref()
                .is_some_and(|t| t.ends_with('Z'))
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                Phase::Checking,
                Phase::Available,
                Phase::Downloading,
                Phase::Downloading,
                Phase::Ready
            ]
        );
    }

    #[tokio::test]
    async fn without_auto_download_it_waits_in_available() {
        let (updates, _) = machine(
            Fake {
                newest: Some("1.1.0".into()),
                ..Fake::default()
            },
            false,
        );
        assert_eq!(updates.check().await.phase, Phase::Available);
        assert_eq!(
            updates.install().await.phase,
            Phase::Available,
            "install needs a finished download"
        );
        assert_eq!(updates.download().await.phase, Phase::Ready);
    }

    #[tokio::test]
    async fn no_new_version_is_up_to_date() {
        let (updates, _) = machine(Fake::default(), true);
        let status = updates.check().await;
        assert_eq!(status.phase, Phase::UpToDate);
        assert_eq!(status.available_version, None);
    }

    #[tokio::test]
    async fn failures_carry_their_code_and_the_next_check_clears_them() {
        let (updates, _) = machine(
            Fake {
                check_error: Some("offline".into()),
                ..Fake::default()
            },
            true,
        );
        let status = updates.check().await;
        assert_eq!(
            (status.phase, status.error_code, status.message.as_deref()),
            (
                Phase::Error,
                Some(FailureCode::CheckFailed),
                Some("offline")
            )
        );
        assert_eq!(
            serde_json::to_value(&status).unwrap()["errorCode"],
            "check_failed"
        );

        let (updates, _) = machine(
            Fake {
                newest: Some("2.0.0".into()),
                download_error: Some("disk full".into()),
                ..Fake::default()
            },
            true,
        );
        let status = updates.check().await;
        assert_eq!(
            (status.phase, status.error_code),
            (Phase::Error, Some(FailureCode::DownloadFailed))
        );
        assert_eq!(status.progress, None);
    }

    #[tokio::test]
    async fn install_runs_once_from_ready_and_reports_failure() {
        let installs = Arc::new(AtomicUsize::new(0));
        let (updates, _) = machine(
            Fake {
                newest: Some("1.1.0".into()),
                install_error: Some("locked".into()),
                installs: installs.clone(),
                ..Fake::default()
            },
            true,
        );
        updates.check().await;
        let status = updates.install().await;
        assert_eq!(
            (status.phase, status.error_code),
            (Phase::Error, Some(FailureCode::InstallFailed))
        );
        assert_eq!(installs.load(Ordering::SeqCst), 1);
        assert_eq!(
            updates.install().await.phase,
            Phase::Error,
            "no second install from the error phase"
        );
        assert_eq!(installs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn preference_changes_merge() {
        let (updates, _) = machine(Fake::default(), true);
        assert_eq!(
            updates.preference(),
            Preference {
                auto_download: true,
                allow_remote_updates: true,
                auto_install: false
            }
        );
        let changed = updates
            .set_preference(&json!({ "autoInstall": true, "autoDownload": false, "ignored": 5 }));
        assert_eq!(
            changed,
            Preference {
                auto_download: false,
                allow_remote_updates: true,
                auto_install: true
            }
        );
        assert_eq!(
            serde_json::to_value(changed).unwrap(),
            json!({ "autoDownload": false, "allowRemoteUpdates": true, "autoInstall": true })
        );
    }

    #[test]
    fn the_preference_file_round_trips_and_survives_damage() {
        let dir = std::env::temp_dir().join(format!("codebot-update-pref-{}", std::process::id()));
        let file = dir.join("nested").join("update-preference.json");
        assert_eq!(read_preference(&file), Preference::default());
        let changed = Preference {
            auto_download: false,
            allow_remote_updates: true,
            auto_install: true,
        };
        write_preference(&file, &changed).unwrap();
        assert_eq!(read_preference(&file), changed);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(stored, json!({ "version": 1, "autoDownload": false, "allowRemoteUpdates": true, "autoInstall": true }));
        std::fs::write(&file, r#"{ "version": 1, "autoDownload": false, "autoInstall": "yes" }"#).unwrap();
        assert_eq!(read_preference(&file), Preference { auto_download: false, ..Preference::default() });
        std::fs::write(&file, r#"{ "version": 2, "autoDownload": false }"#).unwrap();
        assert_eq!(read_preference(&file), Preference::default());
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(read_preference(&file), Preference::default());
        let store = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/update-preference-store.ts")).unwrap();
        assert!(store.contains("const DEFAULT_PREFERENCE: UpdatePreference = { autoDownload: true, allowRemoteUpdates: true, autoInstall: false };"));
        assert!(store.contains(&format!("export const UPDATE_PREFERENCE_FILE = \"{PREFERENCE_FILE}\";")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_updater_is_on_in_a_packaged_app_with_a_key() {
        assert!(updater_switch(None, true, true));
        assert!(!updater_switch(None, true, false));
        assert!(!updater_switch(None, false, true));
        assert!(updater_switch(Some(" On "), false, false));
        assert!(!updater_switch(Some("0"), true, true));
        assert!(updater_switch(Some("maybe"), true, true));
    }

    #[test]
    fn the_feed_is_an_https_folder_plus_the_manifest_name() {
        assert_eq!(
            feed_endpoint("https://example.com/codebot-updates/")
                .unwrap()
                .as_str(),
            "https://example.com/codebot-updates/tauri-latest.json"
        );
        assert_eq!(
            feed_endpoint(" https://example.com/u ").unwrap().as_str(),
            "https://example.com/u/tauri-latest.json"
        );
        for bad in [
            "http://example.com/u/",
            "https://user:pw@example.com/u/",
            "https://example.com/u/?x=1",
            "https://example.com/u/#f",
            "ftp://x/",
            "not a url",
            "",
        ] {
            assert!(feed_endpoint(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn iso_time_matches_javascript() {
        assert_eq!(iso_from_unix_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_unix_millis(1_700_000_000_123),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            iso_from_unix_millis(951_782_400_000),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(
            iso_from_unix_millis(4_102_444_799_999),
            "2099-12-31T23:59:59.999Z"
        );
    }
}
