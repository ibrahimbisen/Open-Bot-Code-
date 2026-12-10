//! The provider lists of `packages/contracts/src/agent-providers.ts` that this crate needs.

/// `AGENT_PROVIDERS`, in order.
pub const AGENT_PROVIDERS: [&str; 18] = [
    "codex",
    "claude",
    "grok",
    "opencode",
    "antigravity",
    "cursor",
    "cline",
    "pi",
    "muse",
    "inception",
    "deepseek",
    "openrouter",
    "hermes",
    "acp",
    "kimi",
    "devin",
    "copilot",
    "mistral",
];

/// `MANAGED_RUNTIME_PROVIDERS`, in order.
pub const MANAGED_RUNTIME_PROVIDERS: [&str; 13] =
    ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "kimi", "devin", "copilot", "mistral", "pi", "muse"];

/// `MANAGED_TOOL_RUNTIMES`.
pub const MANAGED_TOOL_RUNTIMES: [&str; 1] = ["bun"];

/// `KEY_ONLY_PROVIDERS`.
pub const KEY_ONLY_PROVIDERS: [&str; 3] = ["inception", "deepseek", "openrouter"];

/// `INSTALLER_PROVIDERS`.
pub const INSTALLER_PROVIDERS: [&str; 1] = ["hermes"];

/// The runtimes of the manager: `[...MANAGED_RUNTIME_PROVIDERS, ...MANAGED_TOOL_RUNTIMES]`.
pub const RUNTIMES: [&str; 14] = [
    "codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "kimi", "devin", "copilot", "mistral", "pi",
    "muse", "bun",
];

/// The key order of the manager's status record (`#statuses`), which `getStatus` keeps.
pub const STATUS_ORDER: [&str; 14] = [
    "codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "kimi", "pi", "muse", "devin", "copilot",
    "mistral", "bun",
];

pub fn is_agent_provider(value: &str) -> bool {
    AGENT_PROVIDERS.contains(&value)
}

pub fn is_managed_runtime_provider(value: &str) -> bool {
    MANAGED_RUNTIME_PROVIDERS.contains(&value)
}

pub fn is_managed_tool_runtime(value: &str) -> bool {
    MANAGED_TOOL_RUNTIMES.contains(&value)
}

pub fn is_key_only_provider(value: &str) -> bool {
    KEY_ONLY_PROVIDERS.contains(&value)
}

pub fn is_downloadable_provider(value: &str) -> bool {
    is_managed_runtime_provider(value) || INSTALLER_PROVIDERS.contains(&value)
}

/// `browserAddressPasteSupported(provider, platform)`.
pub fn browser_address_paste_supported(provider: &str, platform: &str) -> bool {
    provider == "antigravity" && platform != "win32"
}

/// `agentProviderName(provider)`: the display name of the descriptor table.
pub fn display_name(provider: &str) -> &'static str {
    match provider {
        "codex" => "ChatGPT",
        "claude" => "Claude",
        "grok" => "Grok",
        "opencode" => "OpenCode",
        "antigravity" => "Gemini",
        "cursor" => "Cursor",
        "cline" => "Cline",
        "kimi" => "Kimi",
        "devin" => "Devin",
        "copilot" => "GitHub Copilot",
        "mistral" => "Mistral",
        "pi" => "Pi",
        "muse" => "Muse",
        "inception" => "Inception",
        "deepseek" => "DeepSeek",
        "openrouter" => "OpenRouter",
        "hermes" => "Hermes",
        _ => "Custom agent",
    }
}

/// Node's `process.platform` for this build.
pub fn node_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    }
}

/// Node's `process.arch` for this build.
pub fn node_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        other => other,
    }
}
