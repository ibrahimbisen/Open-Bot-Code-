//! The remote branches: the capabilities and routes of the team protocol files
//! (`packages/contracts/src/team-protocol/*-v1.ts`) and the call of a route through the shared remote servers.
use codebot_app_services::{RemoteRequestInit, RemoteServers};
use serde_json::Value;

use crate::decoders::Decoder;
use crate::fail::{Failure, Outcome};

pub mod capability {
    pub const ADVANCED_FEATURES: &str = "advanced-features-v1";
    pub const AGENT_ACCESS: &str = "agent-access-v1";
    pub const AGENT_MEMORY_LIMIT: &str = "agent-memory-limit-v1";
    pub const BROWSER_SWITCH: &str = "browser-switch-v1";
    pub const BROWSER_TAB_LIMIT: &str = "browser-tab-limit-v1";
    pub const BROWSING_MEMORY: &str = "browsing-memory-v1";
    pub const CACHE_EXPIRY_COMPACTION: &str = "cache-expiry-compaction-v1";
    pub const CLAUDE_CHROME: &str = "claude-chrome-v1";
    pub const PROJECT_SCAFFOLD: &str = "project-scaffold-v1";
    pub const CLAUDE_COMPACT_WINDOW: &str = "claude-compact-window-v1";
    pub const CLAUDE_USER_SETUP: &str = "claude-user-setup-v1";
    pub const HOST_ADMIN: &str = "host-admin-v1";
    pub const HOST_APPEARANCE: &str = "host-appearance-v1";
    pub const HOST_KEY_ROTATION: &str = "host-key-rotation-v1";
    pub const HOST_MEMBER_UPDATE: &str = "host-member-update-v1";
    pub const HOST_PERSONALITY: &str = "host-personality-v1";
    pub const HOST_RELEASE: &str = "host-release-v1";
    pub const HOST_RESTART: &str = "host-restart-v1";
    pub const HOST_SIGNAL_HOME: &str = "host-signal-home-v1";
    pub const HOST_TIMEZONE: &str = "host-timezone-v1";
    pub const HOST_TURN_LIMITS: &str = "host-turn-limits-v1";
    pub const HOST_UPDATE: &str = "host-update-v1";
    pub const HOST_VOICE_MODEL: &str = "host-voice-model-v1";
    pub const MACHINE_RESOURCES: &str = "machine-resources-v1";
    pub const MEMORY_REVIEW: &str = "memory-review-v1";
    pub const MODEL_NAMES: &str = "model-names-v1";
    pub const MODEL_VISIBILITY: &str = "model-visibility-v1";
    pub const PROMPT_CACHE_TTL: &str = "prompt-cache-ttl-v1";
    pub const PROVIDER_ENVIRONMENT: &str = "provider-environment-v1";
    pub const PROVIDER_INSTANCES: &str = "provider-instances-v1";
    pub const SERVER_AUDIT: &str = "server-audit-v1";
    pub const SKILL_LEARNING: &str = "skill-learning-v1";
}

pub mod route {
    pub const HOST_ADMIN_IDENTITY: &str = "/v1/admin/host/identity";
    pub const HOST_APPEARANCE: &str = "/v1/admin/host/appearance";
    pub const HOST_KEY_ROTATE: &str = "/v1/admin/host/key/rotate";
    pub const HOST_RESTART: &str = "/v1/admin/host/restart";
    pub const HOST_RELEASE_STATUS: &str = "/v1/host/release/status";
    pub const HOST_RELEASE_CHECK: &str = "/v1/host/release/check";
    pub const HOST_UPDATE_STATUS: &str = "/v1/admin/host/update/status";
    pub const HOST_UPDATE_CHECK: &str = "/v1/admin/host/update/check";
    pub const HOST_UPDATE_START: &str = "/v1/admin/host/update/start";
    pub const HOST_UPDATE_CANCEL: &str = "/v1/admin/host/update/cancel";
    pub const HOST_UPDATE_SETTINGS: &str = "/v1/admin/host/update/settings";
    pub const HOST_MEMBER_UPDATE_STATUS: &str = "/v1/host/update/status";
    pub const HOST_MEMBER_UPDATE_CHECK: &str = "/v1/host/update/check";
    pub const HOST_MEMBER_UPDATE_START: &str = "/v1/host/update/start";
    pub const HOST_TIMEZONE_SETTINGS: &str = "/v1/admin/host/timezone";
    pub const HOST_TIMEZONE_UPDATE: &str = "/v1/admin/host/timezone/update";
    pub const HOST_VOICE_MODEL_SETTINGS: &str = "/v1/admin/host/voice-model";
    pub const HOST_VOICE_MODEL_CHANGE: &str = "/v1/admin/host/voice-model/change";
    pub const HOST_SIGNAL_HOME_SETTINGS: &str = "/v1/admin/host/signal-home";
    pub const HOST_SIGNAL_HOME_UPDATE: &str = "/v1/admin/host/signal-home/update";
    pub const HOST_TURN_LIMITS_SETTINGS: &str = "/v1/admin/host/turn-limits";
    pub const HOST_TURN_LIMITS_UPDATE: &str = "/v1/admin/host/turn-limits/update";
    pub const HOST_PERSONALITY_SETTINGS: &str = "/v1/host/personality";
    pub const HOST_PERSONALITY_UPDATE: &str = "/v1/admin/host/personality/update";
    pub const AGENT_MEMORY_LIMIT_SETTINGS: &str = "/v1/admin/host/agent-memory-limit";
    pub const AGENT_MEMORY_LIMIT_UPDATE: &str = "/v1/admin/host/agent-memory-limit/update";
    pub const MEMORY_REVIEW_SETTINGS: &str = "/v1/admin/host/memory-review";
    pub const MEMORY_REVIEW_UPDATE: &str = "/v1/admin/host/memory-review/update";
    pub const SKILL_LEARNING_SETTINGS: &str = "/v1/admin/host/skill-learning";
    pub const SKILL_LEARNING_UPDATE: &str = "/v1/admin/host/skill-learning/update";
    pub const BROWSING_MEMORY_SETTINGS: &str = "/v1/admin/host/browsing-memory";
    pub const BROWSING_MEMORY_UPDATE: &str = "/v1/admin/host/browsing-memory/update";
    pub const MACHINE_ALERTS: &str = "/v1/admin/host/machine/alerts";
    pub const MACHINE_ALERTS_UPDATE: &str = "/v1/admin/host/machine/alerts/update";
    pub const PROMPT_CACHE_TTL_SETTINGS: &str = "/v1/admin/host/prompt-cache-ttl";
    pub const PROMPT_CACHE_TTL_UPDATE: &str = "/v1/admin/host/prompt-cache-ttl/update";
    pub const CLAUDE_USER_SETUP_SETTINGS: &str = "/v1/admin/host/claude-user-setup";
    pub const CLAUDE_USER_SETUP_UPDATE: &str = "/v1/admin/host/claude-user-setup/update";
    pub const CLAUDE_CHROME_SETTINGS: &str = "/v1/admin/host/claude-chrome";
    pub const CLAUDE_CHROME_UPDATE: &str = "/v1/admin/host/claude-chrome/update";
    pub const ADVANCED_FEATURES_SETTINGS: &str = "/v1/host/advanced-features";
    pub const ADVANCED_FEATURES_UPDATE: &str = "/v1/admin/host/advanced-features/update";
    pub const BROWSER_SWITCH_SETTINGS: &str = "/v1/host/browser-switch";
    pub const BROWSER_SWITCH_UPDATE: &str = "/v1/admin/host/browser-switch/update";
    pub const BROWSER_TAB_LIMIT_SETTINGS: &str = "/v1/host/browser-tab-limit";
    pub const BROWSER_TAB_LIMIT_UPDATE: &str = "/v1/admin/host/browser-tab-limit/update";
    pub const CACHE_EXPIRY_COMPACTION_SETTINGS: &str = "/v1/admin/host/cache-expiry-compaction";
    pub const CACHE_EXPIRY_COMPACTION_UPDATE: &str = "/v1/admin/host/cache-expiry-compaction/update";
    pub const PROJECT_SCAFFOLD_SETTINGS: &str = "/v1/admin/host/project-scaffold";
    pub const PROJECT_SCAFFOLD_UPDATE: &str = "/v1/admin/host/project-scaffold/update";
    pub const CLAUDE_COMPACT_WINDOW_SETTINGS: &str = "/v1/admin/host/claude-compact-window";
    pub const CLAUDE_COMPACT_WINDOW_UPDATE: &str = "/v1/admin/host/claude-compact-window/update";
    pub const PROVIDER_ENVIRONMENT_SETTINGS: &str = "/v1/admin/host/provider-environment";
    pub const PROVIDER_ENVIRONMENT_UPDATE: &str = "/v1/admin/host/provider-environment/update";
    pub const PROVIDER_INSTANCE_SETTINGS: &str = "/v1/admin/host/provider-instance";
    pub const PROVIDER_INSTANCE_UPDATE: &str = "/v1/admin/host/provider-instance/update";
    pub const MODEL_VISIBILITY_SETTINGS: &str = "/v1/admin/host/model-visibility";
    pub const MODEL_VISIBILITY_UPDATE: &str = "/v1/admin/host/model-visibility/update";
    pub const MODEL_NAMES_SETTINGS: &str = "/v1/admin/host/model-names";
    pub const MODEL_NAMES_UPDATE: &str = "/v1/admin/host/model-names/update";
    pub const AGENT_ACCESS_READ: &str = "/v1/agent-access";
    pub const AGENT_ACCESS_SET: &str = "/v1/agent-access/set";
    pub const SERVER_AUDIT_READ: &str = "/v1/admin/host/audit";

    /// `memberUpdateRoute(adminRoute)` (host-member-update-v1.ts).
    pub fn member_update_route(admin_route: &str) -> Option<&'static str> {
        match admin_route {
            HOST_UPDATE_STATUS => Some(HOST_MEMBER_UPDATE_STATUS),
            HOST_UPDATE_CHECK => Some(HOST_MEMBER_UPDATE_CHECK),
            HOST_UPDATE_START => Some(HOST_MEMBER_UPDATE_START),
            _ => None,
        }
    }
}

/// `remoteServers.request(serverId, route, decoder, { method: "POST", body })`.
pub async fn post(servers: &dyn RemoteServers, server_id: &str, route: &str, body: Value, decode: Decoder) -> Outcome<Value> {
    servers.request_decoded(server_id, route, RemoteRequestInit::post(body), decode).await.map_err(Failure::from)
}

/// The capability check of a remote branch, then the route: `supportsCapability(serverId, capability)` or
/// `new Error(unsupported)`.
pub async fn admin(
    servers: &dyn RemoteServers,
    server_id: &str,
    capability: &str,
    unsupported: &str,
    route: &str,
    body: Value,
    decode: Decoder,
) -> Outcome<Value> {
    if !servers.supports_capability(server_id, capability).await {
        return Err(Failure::text(unsupported));
    }
    post(servers, server_id, route, body, decode).await
}

#[cfg(test)]
mod tests {
    fn constants(source: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for line in source.lines() {
            let line = line.trim();
            if let Some((name, rest)) = line.split_once(": \"")
                && let Some(value) = rest.strip_suffix("\",")
            {
                found.push((name.to_owned(), value.to_owned()));
            }
            if let Some(rest) = line.strip_prefix("export const ")
                && let Some((name, value)) = rest.split_once(" = \"")
                && name.ends_with("_CAPABILITY")
            {
                found.push((name.to_owned(), value.trim_end_matches("\";").to_owned()));
            }
        }
        found
    }

    #[test]
    fn capabilities_and_routes_are_those_of_the_team_protocol() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/contracts/src/team-protocol");
        let mut protocol = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().extension().is_some_and(|e| e == "ts") {
                protocol.extend(constants(&std::fs::read_to_string(entry.path()).unwrap()));
            }
        }
        let ours = include_str!("remote.rs");
        let mut checked = 0;
        for line in ours.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("pub const ") else { continue };
            let Some((_, value)) = rest.split_once(": &str = \"") else { continue };
            let value = value.trim_end_matches("\";");
            assert!(protocol.iter().any(|(_, theirs)| theirs == value), "{value} is not in the team protocol");
            checked += 1;
        }
        assert!(checked > 80, "{checked}");
    }
}
