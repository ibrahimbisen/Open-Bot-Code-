//! The environment the app gives to the Claude CLI. Port of `claudeAgentEnvironment` and
//! `claudeSubagentDefaults` (src/backend/provider-drivers.ts) and of the environment part of
//! `ClaudeAgentClient.#startThread` (src/backend/claude-client.ts: `claudeEnvironment`,
//! `withClaudeClientLabels`, `claudeMcpStartupEnvironment`, the fixed `CLAUDE_CODE_*` switches).
//!
//! The account and provider environment (`accountEnvironment`, `providerEnvironment`) read app state, so the
//! TypeScript side computes them and passes the result in. Everything else is pure and lives here.
//! Order matters like in a JS object: a key keeps the position of its first insertion, a later value replaces it.
use serde_json::{Value, json};

pub type Env = Vec<(String, String)>;

pub fn set(env: &mut Env, name: &str, value: &str) {
    match env.iter_mut().find(|(k, _)| k == name) {
        Some(slot) => slot.1 = value.to_string(),
        None => env.push((name.to_string(), value.to_string())),
    }
}

fn get<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn merge(env: &mut Env, other: &Env) {
    for (k, v) in other {
        set(env, k, v);
    }
}

/// JS truthiness of `env[name]?.trim()`.
fn nonblank(env: &Env, name: &str) -> bool {
    get(env, name).is_some_and(|v| !v.trim().is_empty())
}

pub const DEFAULT_SUBAGENT_MODEL: &str = "opus";
pub const DEFAULT_SUBAGENT_EFFORT: &str = "medium";
/// Value of `MCP_STDIO_PROBE_TIMEOUT_MS` in src/backend/mcp-probe.ts.
pub const MCP_STARTUP_TIMEOUT_MS: u64 = 60_000;

fn subagent_defaults(environment: &Env) -> Env {
    let mut out = Env::new();
    let model_chosen = nonblank(environment, "CLAUDE_CODE_SUBAGENT_MODEL") || nonblank(environment, "ANTHROPIC_BASE_URL");
    if !model_chosen {
        set(&mut out, "CLAUDE_CODE_SUBAGENT_MODEL", DEFAULT_SUBAGENT_MODEL);
    }
    if !nonblank(environment, "CLAUDE_CODE_SUBAGENT_EFFORT") {
        set(&mut out, "CLAUDE_CODE_SUBAGENT_EFFORT", DEFAULT_SUBAGENT_EFFORT);
    }
    out
}

pub struct AgentEnvInput<'a> {
    /// `inherited ?? process.env`: the environment the subagent defaults look at.
    pub inherited: &'a Env,
    /// `{...accountEnvironment(inherited, "count"), ...providerEnvironment("claude")}`, computed by the app.
    pub own: &'a Env,
    /// `promptCacheTtl() === "1h"`.
    pub prompt_cache_1h: bool,
    pub compact_window: Option<i64>,
}

/// `claudeAgentEnvironment(context)(inherited)`.
pub fn agent_environment(input: &AgentEnvInput<'_>) -> Env {
    let mut out = Env::new();
    if input.prompt_cache_1h {
        set(&mut out, "ENABLE_PROMPT_CACHING_1H", "1");
    }
    if let Some(window) = input.compact_window {
        set(&mut out, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", &window.to_string());
    }
    let mut looked_at = input.inherited.clone();
    merge(&mut looked_at, input.own);
    merge(&mut out, &subagent_defaults(&looked_at));
    merge(&mut out, input.own);
    out
}

pub const CLIENT_LABELS: [(&str, &str); 4] = [
    ("CLAUDE_AGENT_SDK_CLIENT_APP", "codebot/0.1.0"),
    ("CLAUDE_CODE_ARTIFACT", "0"),
    ("CLAUDE_CODE_ENTRYPOINT", "codebot"),
    ("CLAUDE_CODE_SILENT_TURN_REMINDER", "0"),
];

pub struct CliEnvInput<'a> {
    /// `process.env` of the app.
    pub process_env: &'a Env,
    /// `cli.launchPath` (the `PATH` the CLI needs), if any.
    pub cli_launch_path: Option<&'a str>,
    /// True when the CLI is the managed copy (`cli.source === "managed"`): its updater is off.
    pub managed: bool,
    /// Result of `cliLaunchPath(...)`: replaces `PATH` when set.
    pub launch_path: Option<&'a str>,
    /// `agentEnvironment()` plus the fallback `ANTHROPIC_API_KEY`.
    pub agent_env: &'a Env,
    pub resume: bool,
    /// True when the thread has MCP servers (the "handoff").
    pub mcp_handoff: bool,
    pub channel_tools: bool,
}

/// The `cliEnvironment` object of `#startThread`.
pub fn cli_environment(input: &CliEnvInput<'_>) -> Env {
    let mut env = input.process_env.clone();
    if let Some(path) = input.cli_launch_path.filter(|p| !p.is_empty()) {
        set(&mut env, "PATH", path);
    }
    if input.managed {
        set(&mut env, "DISABLE_AUTOUPDATER", "1");
    }
    if let Some(path) = input.launch_path.filter(|p| !p.is_empty()) {
        set(&mut env, "PATH", path);
    }
    merge(&mut env, input.agent_env);
    env
}

pub fn terminal_tools(channel_tools: bool) -> Vec<&'static str> {
    let mut tools = vec!["mcp__codebot__routine_no_update"];
    if channel_tools {
        tools.extend(["mcp__codebot__channel_result", "mcp__codebot__channel_reply"]);
    }
    tools
}

/// The `env` option passed to the SDK `query()`.
pub fn query_environment(input: &CliEnvInput<'_>) -> Env {
    let cli = cli_environment(input);
    let mut env = cli.clone();
    merge(&mut env, &CLIENT_LABELS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
    if get(&cli, "ANTHROPIC_API_KEY").is_some_and(|k| !k.is_empty()) {
        set(&mut env, "CLAUDE_CODE_ENTRYPOINT", "sdk-ts");
    }
    if input.mcp_handoff && !nonblank(&cli, "MCP_TIMEOUT") {
        set(&mut env, "MCP_TIMEOUT", &MCP_STARTUP_TIMEOUT_MS.to_string());
    }
    if input.resume && get(&cli, "MCP_CONNECTION_NONBLOCKING").is_none() {
        set(&mut env, "MCP_CONNECTION_NONBLOCKING", "0");
    }
    set(&mut env, "CLAUDE_CODE_ENABLE_TODO_TOOLS", "1");
    set(&mut env, "CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    if input.mcp_handoff {
        set(&mut env, "CLAUDE_CODE_TERMINAL_MCP_TOOLS", &terminal_tools(input.channel_tools).join(","));
    }
    env
}

fn env_from(value: Option<&Value>) -> Env {
    value
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| match v {
                    Value::String(s) => Some((k.clone(), s.clone())),
                    Value::Null => None,
                    other => Some((k.clone(), other.to_string())),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn env_to_json(env: &Env) -> Value {
    Value::Object(env.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
}

/// JSON entry for the host endpoints `claude:agentEnvironment` and `claude:queryEnvironment`.
pub fn agent_environment_json(params: &Value) -> Value {
    let inherited = env_from(params.get("inherited"));
    let own = env_from(params.get("own"));
    env_to_json(&agent_environment(&AgentEnvInput {
        inherited: &inherited,
        own: &own,
        prompt_cache_1h: params.get("promptCacheTtl").and_then(Value::as_str) == Some("1h"),
        compact_window: params.get("compactWindow").and_then(Value::as_i64),
    }))
}

pub fn query_environment_json(params: &Value) -> Value {
    let process_env = env_from(params.get("processEnv"));
    let agent_env = env_from(params.get("agentEnv"));
    let s = |k: &str| params.get(k).and_then(Value::as_str);
    let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
    env_to_json(&query_environment(&CliEnvInput {
        process_env: &process_env,
        cli_launch_path: s("cliLaunchPath"),
        managed: b("managed"),
        launch_path: s("launchPath"),
        agent_env: &agent_env,
        resume: b("resume"),
        mcp_handoff: b("mcpHandoff"),
        channel_tools: b("channelTools"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn defaults_for_subagents_and_cache() {
        let inherited = env(&[]);
        let own = env(&[("A", "1")]);
        let out = agent_environment(&AgentEnvInput { inherited: &inherited, own: &own, prompt_cache_1h: true, compact_window: Some(200_000) });
        assert_eq!(
            out,
            env(&[
                ("ENABLE_PROMPT_CACHING_1H", "1"),
                ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "200000"),
                ("CLAUDE_CODE_SUBAGENT_MODEL", "opus"),
                ("CLAUDE_CODE_SUBAGENT_EFFORT", "medium"),
                ("A", "1"),
            ])
        );
    }

    #[test]
    fn base_url_or_chosen_model_skips_the_model_default() {
        let inherited = env(&[("CLAUDE_CODE_SUBAGENT_EFFORT", " high ")]);
        let own = env(&[("ANTHROPIC_BASE_URL", "http://x")]);
        let out = agent_environment(&AgentEnvInput { inherited: &inherited, own: &own, prompt_cache_1h: false, compact_window: None });
        assert_eq!(out, env(&[("ANTHROPIC_BASE_URL", "http://x")]));
    }

    #[test]
    fn own_values_replace_defaults_in_place() {
        let own = env(&[("CLAUDE_CODE_SUBAGENT_MODEL", "sonnet")]);
        let out = agent_environment(&AgentEnvInput { inherited: &env(&[]), own: &own, prompt_cache_1h: false, compact_window: None });
        assert_eq!(out, env(&[("CLAUDE_CODE_SUBAGENT_EFFORT", "medium"), ("CLAUDE_CODE_SUBAGENT_MODEL", "sonnet")]));
    }
}
