//! `context.agentEnvironment(inherited, gitConfig)` of `application-services.ts`: the variables the app gives every
//! agent process, `{ ...agentDisplayEnvironment(process.platform), ...githubConnector.agentEnvironment(inherited,
//! gitConfig) }`. The display part is `agent-display.ts`; the GitHub part is `GitHubConnector::agent_environment`
//! (only while an agent may use the connection). Neither part holds a secret: the GitHub helper reads the token from
//! the private token files, and those tokens are registered for redaction when they are loaded or written
//! (`github/mod.rs`, `github/bot_tokens.rs`), as in TS.

use crate::Connectors;
use crate::github::tools::GitConfigForm;
use std::collections::BTreeMap;

/// The variables, in the key order of the TS object.
pub type Env = Vec<(String, String)>;

/// `agentDisplayEnvironment(platform, environment)`: on Linux, `CODEBOT_AGENT_DISPLAY` (when not empty) becomes the
/// agents' `DISPLAY`, so their windows open on a separate display. Nothing on other systems.
pub fn display_environment(platform: &str, environment: &BTreeMap<String, String>) -> Env {
    match environment.get("CODEBOT_AGENT_DISPLAY") {
        Some(display) if platform == "linux" && !display.is_empty() => vec![("DISPLAY".to_owned(), display.clone())],
        _ => Vec::new(),
    }
}

/// `hasSeparateAgentDisplay(platform, environment)`.
pub fn has_separate_display(platform: &str, environment: &BTreeMap<String, String>) -> bool {
    display_environment(platform, environment).iter().any(|(key, _)| key == "DISPLAY")
}

/// `{ ...first, ...second }`: a later value replaces an earlier one and keeps its place.
pub fn merge(parts: impl IntoIterator<Item = Env>) -> Env {
    let mut merged: Env = Vec::new();
    for (key, value) in parts.into_iter().flatten() {
        match merged.iter_mut().find(|(name, _)| *name == key) {
            Some(slot) => slot.1 = value,
            None => merged.push((key, value)),
        }
    }
    merged
}

/// `process.platform` (`linux`, `darwin`, `windows` as `win32`): only `linux` matters here.
pub fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

/// `process.env` (variables that are not UTF-8 are left out, as Node cannot hold them either).
pub fn process_environment() -> BTreeMap<String, String> {
    std::env::vars_os().filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?))).collect()
}

impl Connectors {
    /// `context.agentEnvironment(inherited, gitConfig)` with this process: `inherited` defaults to `process.env` and
    /// `form` to `"parameters"`, as in TS. Read it again for each agent start: the GitHub part follows the connection.
    pub fn agent_environment(&self, inherited: Option<&BTreeMap<String, String>>, form: GitConfigForm) -> Env {
        let environment = process_environment();
        self.agent_environment_on(platform(), &environment, inherited.unwrap_or(&environment), form)
    }

    /// `agent_environment` for a given system and `process.env` (tests).
    pub fn agent_environment_on(&self, platform: &str, environment: &BTreeMap<String, String>, inherited: &BTreeMap<String, String>, form: GitConfigForm) -> Env {
        merge([display_environment(platform, environment), self.github().agent_environment(inherited, form)])
    }
}
