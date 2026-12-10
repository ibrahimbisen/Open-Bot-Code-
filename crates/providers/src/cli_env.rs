//! The CLI paths and home folders that the app reads from the environment: `configuredCliPath` (`src/backend/cli.ts`),
//! `codexHomeDirectory`, `kimiHomeDirectory` and `kimiCodeHomeDirectory` (`src/backend/process-confinement.ts`).
//! Conformance: `tests/cli_env.rs` against `tests/fixtures/cli-env.cases.json`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use codebot_runtime::js_text::js_trim;

pub use crate::kimi::{Env, home_directory, kimi_code_home_directory, kimi_home_directory};

/// The name of the variable that sets the CLI of `provider`: `CODEBOT_<PROVIDER>_PATH`.
pub fn cli_path_variable(provider: &str) -> String {
    format!("CODEBOT_{}_PATH", provider.to_uppercase())
}

/// `configuredCliPath(provider)`: `CODEBOT_<PROVIDER>_PATH` of this process, trimmed; `None` when it is not set or
/// blank. The process environment is read as `process.env` reads it (on Windows the name is not case sensitive).
pub fn configured_cli_path(provider: &str) -> Option<String> {
    configured_text(std::env::var_os(cli_path_variable(provider)))
}

/// [`configured_cli_path`] with the value of the variable given.
pub fn configured_cli_path_of(value: Option<&str>) -> Option<String> {
    configured_text(value.map(OsString::from))
}

fn configured_text(value: Option<OsString>) -> Option<String> {
    let value = value?.to_string_lossy().into_owned();
    let trimmed = js_trim(&value);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `codexHomeDirectory(env, home)`: `CODEX_HOME` trimmed, else `<home>/.codex`.
pub fn codex_home_directory(env: &Env, home: &str) -> PathBuf {
    match env.get("CODEX_HOME").map(|value| js_trim(value)).filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => Path::new(home).join(".codex"),
    }
}

/// `codexHomeDirectory()` with the defaults: the `CODEX_HOME` of this process (read as `process.env` reads it) and the
/// home folder of the user.
pub fn process_codex_home_directory() -> PathBuf {
    match configured_text(std::env::var_os("CODEX_HOME")) {
        Some(value) => PathBuf::from(value),
        None => Path::new(&home_directory()).join(".codex"),
    }
}
