//! Permission prompts and state as data. Same JSON as `ComputerUseState` in packages/contracts/src/ipc-app-auth.ts.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MacPermissionId {
    ScreenRecording,
    Accessibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComputerUseStatus {
    Unsupported,
    DriverMissing,
    PermissionsRequired,
    RestartRequired,
    Ready,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUsePermission {
    pub id: MacPermissionId,
    pub granted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUseState {
    pub status: ComputerUseStatus,
    pub permissions: Vec<ComputerUsePermission>,
    /// Message key plus arguments, rendered by TypeScript. `None` means no message.
    pub message: Option<String>,
    /// Values for `{placeholders}` of the message (for example `reason`). Left out of the JSON when empty.
    #[serde(default, rename = "messageArgs", skip_serializing_if = "Option::is_none")]
    pub message_args: Option<serde_json::Value>,
}

/// Permissions the platform needs before the driver is usable (macOS only).
pub fn required_permissions(platform: &str) -> &'static [MacPermissionId] {
    if platform == "darwin" { &[MacPermissionId::ScreenRecording, MacPermissionId::Accessibility] } else { &[] }
}

pub fn ungranted(platform: &str) -> Vec<ComputerUsePermission> {
    required_permissions(platform).iter().map(|&id| ComputerUsePermission { id, granted: false }).collect()
}

pub fn initial_state(platform: &str, supported: bool, driver_found: bool) -> ComputerUseState {
    let (status, message) = if !supported {
        (ComputerUseStatus::Unsupported, Some("status.computerUse.unsupported".to_string()))
    } else if !driver_found {
        (ComputerUseStatus::DriverMissing, Some("status.computerUse.driverMissing".to_string()))
    } else {
        (ComputerUseStatus::PermissionsRequired, None)
    };
    ComputerUseState { status, permissions: ungranted(platform), message, message_args: None }
}

pub fn error_state(platform: &str, message_key: &str) -> ComputerUseState {
    ComputerUseState { status: ComputerUseStatus::Error, permissions: ungranted(platform), message: Some(message_key.to_string()), message_args: None }
}

/// What the runtime does once the daemon answered a permission read (cua-driver-runtime.ts `state()`).
pub fn state_from_read(platform: &str, permissions: Vec<ComputerUsePermission>, wayland_input_refused: bool, was_ready_before_grant: bool) -> ComputerUseState {
    let granted = required_permissions(platform).iter().all(|id| permissions.iter().any(|p| p.id == *id && p.granted));
    if !granted {
        return ComputerUseState { status: ComputerUseStatus::PermissionsRequired, permissions, message: None, message_args: None };
    }
    if was_ready_before_grant {
        return ComputerUseState { status: ComputerUseStatus::RestartRequired, permissions, message: None, message_args: None };
    }
    let message = wayland_input_refused.then(|| "status.computerUse.inputRefused".to_string());
    ComputerUseState { status: ComputerUseStatus::Ready, permissions, message, message_args: None }
}

/// Ids still missing, in platform order (`missingPermissions()` in TS).
pub fn missing(state: &ComputerUseState) -> Vec<MacPermissionId> {
    if state.status != ComputerUseStatus::PermissionsRequired {
        return vec![];
    }
    state.permissions.iter().filter(|p| !p.granted).map(|p| p.id).collect()
}

/// Sunshine's own setup answer (`sunshineSetupSchema` in sunshine-moonlight-runtime.ts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SunshineSetup {
    pub host_name: String,
    pub username: String,
    pub screen_recording: Allowed,
    pub accessibility: Allowed,
    pub gui_session: Allowed,
    pub displays: DisplaysAccess,
    pub restart_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Allowed {
    Allowed,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplaysAccess {
    Allowed,
    Unavailable,
    Failed,
}

/// Rule for one more prompt: which permissions the remote desktop still needs from the user.
pub fn sunshine_missing(setup: &SunshineSetup) -> Vec<&'static str> {
    let mut missing = vec![];
    if setup.screen_recording == Allowed::Blocked {
        missing.push("screen-recording");
    }
    if setup.accessibility == Allowed::Blocked {
        missing.push("accessibility");
    }
    if setup.gui_session == Allowed::Blocked {
        missing.push("gui-session");
    }
    missing
}
