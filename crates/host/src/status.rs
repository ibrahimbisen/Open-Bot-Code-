//! `HostStatus` (`packages/contracts/src/ipc-team-host.ts`) and `initialHostStatus` of `host-service.ts`.
use codebot_team::store::TeamIdentity;
use serde::Serialize;
use serde_json::Value;

/// `HostPhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HostPhase {
    Unconfigured,
    Idle,
    Starting,
    Online,
    Stopping,
    Error,
}

/// `HostStatus`, with the fields in the order of `initialHostStatus` (the order Electron sends).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub phase: HostPhase,
    pub configured: bool,
    pub enabled_on_launch: bool,
    pub server_id: Option<String>,
    pub server_name: Option<String>,
    pub logo_url: Option<String>,
    pub appearance: Option<Value>,
    pub api_url: Option<String>,
    pub api_online: bool,
    pub remote_desktop_ready: bool,
    pub remote_desktop_screen_recording_denied: bool,
    pub remote_desktop_needs_x11_session: bool,
    pub remote_desktop_unattended: bool,
    pub remote_desktop_active_sessions: u32,
    pub remote_desktop_max_sessions: u32,
    pub message: Option<String>,
}

impl HostStatus {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// `initialHostStatus(identity, unattended)`.
pub fn initial_host_status(identity: Option<&TeamIdentity>, unattended: bool) -> HostStatus {
    HostStatus {
        phase: if identity.is_some() { HostPhase::Idle } else { HostPhase::Unconfigured },
        configured: identity.is_some(),
        enabled_on_launch: identity.is_some_and(|identity| identity.enabled_on_launch),
        server_id: identity.map(|identity| identity.server_id.clone()),
        server_name: identity.map(|identity| identity.server_name.clone()),
        logo_url: identity.and_then(|identity| identity.logo_version.as_deref()).filter(|v| !v.is_empty()).map(server_logo_url),
        appearance: identity.and_then(|identity| identity.appearance.clone()),
        api_url: None,
        api_online: false,
        remote_desktop_ready: false,
        remote_desktop_screen_recording_denied: false,
        remote_desktop_needs_x11_session: false,
        remote_desktop_unattended: unattended,
        remote_desktop_active_sessions: 0,
        remote_desktop_max_sessions: 4,
        message: None,
    }
}

/// `serverLogoUrl(version)`: `codebot-server-logo://local/logo?v=<encodeURIComponent(version)>`.
pub fn server_logo_url(version: &str) -> String {
    format!("codebot-server-logo://local/logo?v={}", encode_uri_component(version))
}

/// `encodeURIComponent`: every UTF-8 byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as `%XX`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A patch of `#setStatus(patch)`: only the fields that are `Some` change.
#[derive(Debug, Clone, Default)]
pub struct StatusPatch {
    pub phase: Option<HostPhase>,
    pub configured: Option<bool>,
    pub enabled_on_launch: Option<bool>,
    pub server_id: Option<Option<String>>,
    pub server_name: Option<Option<String>>,
    pub logo_url: Option<Option<String>>,
    pub appearance: Option<Option<Value>>,
    pub api_url: Option<Option<String>>,
    pub api_online: Option<bool>,
    pub message: Option<Option<String>>,
}

impl HostStatus {
    pub fn apply(&mut self, patch: StatusPatch) {
        if let Some(value) = patch.phase {
            self.phase = value;
        }
        if let Some(value) = patch.configured {
            self.configured = value;
        }
        if let Some(value) = patch.enabled_on_launch {
            self.enabled_on_launch = value;
        }
        if let Some(value) = patch.server_id {
            self.server_id = value;
        }
        if let Some(value) = patch.server_name {
            self.server_name = value;
        }
        if let Some(value) = patch.logo_url {
            self.logo_url = value;
        }
        if let Some(value) = patch.appearance {
            self.appearance = value;
        }
        if let Some(value) = patch.api_url {
            self.api_url = value;
        }
        if let Some(value) = patch.api_online {
            self.api_online = value;
        }
        if let Some(value) = patch.message {
            self.message = value;
        }
    }
}

/// The logo URL of an identity (`identity.logoVersion ? serverLogoUrl(identity.logoVersion) : null`).
pub fn identity_logo_url(identity: &TeamIdentity) -> Option<String> {
    identity.logo_version.as_deref().filter(|version| !version.is_empty()).map(server_logo_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_url_encodes_like_encode_uri_component() {
        assert_eq!(server_logo_url("a b/c?d"), "codebot-server-logo://local/logo?v=a%20b%2Fc%3Fd");
        assert_eq!(encode_uri_component("é-_.!~*'()"), "%C3%A9-_.!~*'()");
    }

    #[test]
    fn the_initial_status_without_an_identity_is_unconfigured() {
        let status = initial_host_status(None, false).to_value();
        assert_eq!(
            serde_json::to_string(&status).unwrap(),
            r#"{"phase":"unconfigured","configured":false,"enabledOnLaunch":false,"serverId":null,"serverName":null,"logoUrl":null,"appearance":null,"apiUrl":null,"apiOnline":false,"remoteDesktopReady":false,"remoteDesktopScreenRecordingDenied":false,"remoteDesktopNeedsX11Session":false,"remoteDesktopUnattended":false,"remoteDesktopActiveSessions":0,"remoteDesktopMaxSessions":4,"message":null}"#
        );
    }
}
