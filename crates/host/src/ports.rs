//! What `HostService` uses from other parts of the app (the options of `HostServiceOptions` in `host-service.ts`),
//! as traits, with the default each one has in the Tauri app until its owner gives a real one:
//! - [`HostAccount`]: the signed-in account (`getSignedInUser`; AUTH: `codebot_account::CentralAuth`). Default: no
//!   account (`error.auth.signInFirst`, `http/401/unauthorized`), with the state "unknown" (no activation at start).
//! - [`ControlPlane`]: the central account service calls of the host (`registerRemoteHost`, invites, members, ...;
//!   AUTH). Default: every call is refused as a signed-out `requestAuthorized` (`error.auth.signInRequired`).
//! - [`RemoteScreen`]: the remote screen gateway (`remote-screen-gateway.ts`; S10 / SRV1). Default: the gateway with no
//!   runtime installed (no sessions; ready only with runtime paths).
//! - [`TeamApi`]: the Team API server of the host (`team-api-server.ts`; p4-team). Default: [`LocalTeamApi`], the
//!   state of a server that is not reachable from outside (presence from the store, no clients, no port).
//! - [`WebRtcGateway`]: the WebRTC host gateway (`team-webrtc-host-gateway.ts`; S10). Default: none (Electron's
//!   `error.host.webRtcNotConfigured` path).
//! - [`BrowserControl`]: `browser.releaseUserControlHeldBy` and the browser view gateway (browser owner). Default:
//!   nothing held, nothing to release.
//! - [`LockedScreenAccess`]: `RemoteDesktopLockedAccess` (`remote-desktop-locked-access.ts`).
//! - [`MemberStores`]: the per member stores that forget a removed member (server audit, agent access, notification
//!   levels, sidebar pins; HOSTADMIN).
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use codebot_team::store::{AvatarImage, CentralUser, MemberSummary, RemoteDirectoryMember, TeamRole};
use serde_json::{Map, Value};

use crate::error::HostError;
use crate::texts::text;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type HostResult<T> = Result<T, HostError>;

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

// ------------------------------------------------------------------------------------------------------ account

/// The state of the account service (`centralAuth.getState().status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountState {
    /// Not known yet (the account service is loading, or not in this app yet): the host is not activated.
    Unknown,
    SignedOut,
    SignedIn(CentralUser),
}

pub trait HostAccount: Send + Sync {
    /// `getSignedInUser()`: the account, or `AuthApiError(401, "unauthorized", sourceText("error.auth.signInFirst"))`.
    fn signed_in_user(&self) -> HostResult<CentralUser>;
    /// The state at the app start (`application-services.ts` activates the host with it).
    fn state(&self) -> AccountState;
}

/// No account service: every call answers as Electron with no one signed in.
#[derive(Debug, Default)]
pub struct NoAccount;

impl HostAccount for NoAccount {
    fn signed_in_user(&self) -> HostResult<CentralUser> {
        Err(HostError::auth(401, "unauthorized", text("error.auth.signInFirst")))
    }

    fn state(&self) -> AccountState {
        AccountState::Unknown
    }
}

// ------------------------------------------------------------------------------------------------ control plane

/// The input of `registerRemoteHost`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterHost {
    pub host_id: String,
    pub name: String,
    pub owner_membership_id: String,
    pub device_public_key: Option<String>,
    pub automatic: bool,
}

/// The answer of `issueRemoteHostTicket`.
#[derive(Debug, Clone, PartialEq)]
pub struct HostTicket {
    pub ticket: String,
    pub signal_url: String,
    pub expires_at: f64,
}

/// The input of `createRemoteInvite`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInviteInput {
    pub role: TeamRole,
    pub email: Option<String>,
    pub permanent: Option<bool>,
}

/// The answer of `createRemoteInvite`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatedRemoteInvite {
    pub invite_id: String,
    pub token: String,
    pub expires_at: f64,
    pub permanent: bool,
    pub use_count: u64,
}

/// An entry of `listRemoteInvites`.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteInvite {
    pub invite_id: String,
    pub role: TeamRole,
    pub email: Option<String>,
    pub expires_at: f64,
    pub used_at: Option<f64>,
    pub revoked_at: Option<f64>,
    pub permanent: bool,
    pub use_count: u64,
}

/// The input of `sendTeamInviteEmail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteEmail {
    pub email: String,
    pub server_name: String,
    pub invite_url: String,
    pub role: TeamRole,
}

/// The central account service calls of the host. Every call can fail as `CentralAuthManager` does (the cause of
/// its `CentralAuthOperationError`: an `AuthApiError`, a network error, ...).
pub trait ControlPlane: Send + Sync {
    /// `centralAuth.resolveApiUrl("/")` (`remoteControlPlaneUrl`).
    fn control_plane_url(&self) -> Option<String>;
    fn register_remote_host(&self, input: RegisterHost) -> BoxFuture<'_, HostResult<()>>;
    /// `handOverRemoteHostKey(hostId, handover)`: true when accepted.
    fn hand_over_remote_host_key(&self, host_id: String, handover: Value) -> BoxFuture<'_, HostResult<bool>>;
    fn issue_remote_host_ticket(
        &self,
        host_id: String,
        failed_signal_url: Option<String>,
    ) -> BoxFuture<'_, HostResult<HostTicket>>;
    fn list_remote_members(&self, host_id: String) -> BoxFuture<'_, HostResult<Vec<RemoteDirectoryMember>>>;
    fn update_remote_member(
        &self,
        host_id: String,
        membership_id: String,
        role: TeamRole,
        reactivate: bool,
    ) -> BoxFuture<'_, HostResult<()>>;
    fn remove_remote_member(&self, host_id: String, membership_id: String) -> BoxFuture<'_, HostResult<()>>;
    fn create_remote_invite(
        &self,
        host_id: String,
        input: RemoteInviteInput,
    ) -> BoxFuture<'_, HostResult<CreatedRemoteInvite>>;
    fn list_remote_invites(&self, host_id: String) -> BoxFuture<'_, HostResult<Vec<RemoteInvite>>>;
    fn revoke_remote_invite(&self, invite_id: String) -> BoxFuture<'_, HostResult<()>>;
    fn send_team_invite_email(&self, input: InviteEmail) -> BoxFuture<'_, HostResult<()>>;
    fn update_remote_host_logo(
        &self,
        host_id: String,
        image: Option<AvatarImage>,
        version: Option<String>,
    ) -> BoxFuture<'_, HostResult<()>>;
    fn update_remote_host_appearance(&self, host_id: String, appearance: Option<Value>) -> BoxFuture<'_, HostResult<()>>;
    fn end_remote_session(&self, session_id: String) -> BoxFuture<'_, HostResult<()>>;
}

/// `UNCONFIGURED_API_URL` of `central-auth-manager.ts`, resolved against `/`.
pub const UNCONFIGURED_CONTROL_PLANE_URL: &str = "http://account-service.invalid/";

/// No session with the account service: every call fails before any request, as `#authorizedRequestEffect` does.
#[derive(Debug, Clone)]
pub struct SignedOutControlPlane {
    pub url: String,
}

impl Default for SignedOutControlPlane {
    fn default() -> Self {
        Self { url: UNCONFIGURED_CONTROL_PLANE_URL.to_string() }
    }
}

fn sign_in_required<T: Send + 'static>() -> BoxFuture<'static, HostResult<T>> {
    ready(Err(HostError::auth(401, "unauthorized", text("error.auth.signInRequired"))))
}

impl ControlPlane for SignedOutControlPlane {
    fn control_plane_url(&self) -> Option<String> {
        Some(self.url.clone())
    }
    fn register_remote_host(&self, _input: RegisterHost) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn hand_over_remote_host_key(&self, _host_id: String, _handover: Value) -> BoxFuture<'_, HostResult<bool>> {
        sign_in_required()
    }
    fn issue_remote_host_ticket(&self, _: String, _: Option<String>) -> BoxFuture<'_, HostResult<HostTicket>> {
        sign_in_required()
    }
    fn list_remote_members(&self, _host_id: String) -> BoxFuture<'_, HostResult<Vec<RemoteDirectoryMember>>> {
        sign_in_required()
    }
    fn update_remote_member(&self, _: String, _: String, _: TeamRole, _: bool) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn remove_remote_member(&self, _: String, _: String) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn create_remote_invite(&self, _: String, _: RemoteInviteInput) -> BoxFuture<'_, HostResult<CreatedRemoteInvite>> {
        sign_in_required()
    }
    fn list_remote_invites(&self, _host_id: String) -> BoxFuture<'_, HostResult<Vec<RemoteInvite>>> {
        sign_in_required()
    }
    fn revoke_remote_invite(&self, _invite_id: String) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn send_team_invite_email(&self, _input: InviteEmail) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn update_remote_host_logo(&self, _: String, _: Option<AvatarImage>, _: Option<String>) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn update_remote_host_appearance(&self, _: String, _: Option<Value>) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
    fn end_remote_session(&self, _session_id: String) -> BoxFuture<'_, HostResult<()>> {
        sign_in_required()
    }
}

// ------------------------------------------------------------------------------------------------- remote screen

/// The parts of `RemoteDesktopCapabilities` that the host status reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCapabilities {
    /// `darwin`, `win32` or `linux`.
    pub platform: String,
    pub ready: bool,
    pub unattended: bool,
    pub active_sessions: u32,
    pub max_sessions: u32,
}

pub trait RemoteScreen: Send + Sync {
    fn capabilities(&self) -> ScreenCapabilities;
    fn screen_recording_denied(&self) -> bool;
    fn needs_x11_session(&self) -> bool;
    fn close_all_sessions(&self) -> BoxFuture<'_, HostResult<()>>;
    fn revoke_member(&self, member_id: String) -> BoxFuture<'_, HostResult<()>>;
    fn revoke_team_session(&self, session_id: String) -> BoxFuture<'_, HostResult<()>>;
    fn recheck_screen_recording(&self) -> BoxFuture<'_, HostResult<()>>;
}

/// `REMOTE_DESKTOP_MAX_SESSIONS`.
pub const REMOTE_DESKTOP_MAX_SESSIONS: u32 = 4;

/// `normalizeRemoteDesktopPlatform(process.platform)`.
pub fn app_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    }
}

/// `isX11Session(env)`: `DISPLAY` set, no `WAYLAND_DISPLAY`, and `XDG_SESSION_TYPE` is not `wayland`.
pub fn is_x11_session(variable: impl Fn(&str) -> Option<String>) -> bool {
    variable("DISPLAY").is_some_and(|value| !value.is_empty())
        && variable("WAYLAND_DISPLAY").is_none_or(|value| value.is_empty())
        && variable("XDG_SESSION_TYPE").as_deref() != Some("wayland")
}

/// `RemoteScreenGateway` without a running runtime: no sessions, `ready` when the runtime is installed (and the
/// Linux session is X11), `unattended` from the option or the locked screen access.
pub struct IdleRemoteScreen {
    platform: String,
    runtime_installed: bool,
    unattended: bool,
    linux_without_x11: bool,
    locked_access: Option<Arc<dyn LockedScreenAccess>>,
}

impl IdleRemoteScreen {
    pub fn new(
        platform: &str,
        runtime_installed: bool,
        unattended: bool,
        locked_access: Option<Arc<dyn LockedScreenAccess>>,
    ) -> Self {
        let linux_without_x11 = platform == "linux" && !is_x11_session(|name| std::env::var(name).ok());
        Self { platform: platform.to_string(), runtime_installed, unattended, linux_without_x11, locked_access }
    }
}

impl RemoteScreen for IdleRemoteScreen {
    fn capabilities(&self) -> ScreenCapabilities {
        ScreenCapabilities {
            platform: self.platform.clone(),
            ready: !self.linux_without_x11 && self.runtime_installed,
            unattended: self.unattended || self.locked_access.as_ref().is_some_and(|access| access.active()),
            active_sessions: 0,
            max_sessions: REMOTE_DESKTOP_MAX_SESSIONS,
        }
    }
    fn screen_recording_denied(&self) -> bool {
        false
    }
    fn needs_x11_session(&self) -> bool {
        self.linux_without_x11
    }
    fn close_all_sessions(&self) -> BoxFuture<'_, HostResult<()>> {
        ready(Ok(()))
    }
    fn revoke_member(&self, _member_id: String) -> BoxFuture<'_, HostResult<()>> {
        ready(Ok(()))
    }
    fn revoke_team_session(&self, _session_id: String) -> BoxFuture<'_, HostResult<()>> {
        ready(Ok(()))
    }
    fn recheck_screen_recording(&self) -> BoxFuture<'_, HostResult<()>> {
        // `if (this.#linuxWithoutX11 || !this.#options.runtimePaths) return this.#screenRecordingDenied;` The runtime
        // check of an installed runtime belongs to the gateway that runs it.
        ready(Ok(()))
    }
}

// ----------------------------------------------------------------------------------------------------- team api

pub trait TeamApi: Send + Sync {
    /// `api.start()`: the local port.
    fn start(&self) -> BoxFuture<'_, HostResult<Option<u16>>>;
    fn stop(&self) -> BoxFuture<'_, HostResult<()>>;
    /// `api.port`.
    fn port(&self) -> Option<u16>;
    /// `api.getPresence()` over the members of the store.
    fn presence(&self, server_id: Option<&str>, members: &[MemberSummary], now_iso: String) -> Value;
    fn refresh_presence(&self) {}
    fn refresh_identity(&self) {}
    fn refresh_appearance(&self) {}
    fn agent_access_changed(&self) {}
    /// `api.setLocalTyping(agentId, typing)`; true when the presence changed.
    fn set_local_typing(&self, _agent_id: Option<String>, _typing: bool) -> bool {
        false
    }
}

/// The Team API server state of a host whose server is not reachable from other computers: no clients, and the
/// owner is online while the server runs.
#[derive(Default)]
pub struct LocalTeamApi {
    state: Mutex<LocalApiState>,
}

#[derive(Default)]
struct LocalApiState {
    running: bool,
    typing_agent_id: Option<String>,
}

impl LocalTeamApi {
    fn lock(&self) -> std::sync::MutexGuard<'_, LocalApiState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TeamApi for LocalTeamApi {
    fn start(&self) -> BoxFuture<'_, HostResult<Option<u16>>> {
        self.lock().running = true;
        ready(Ok(None))
    }
    fn stop(&self) -> BoxFuture<'_, HostResult<()>> {
        let mut state = self.lock();
        state.running = false;
        state.typing_agent_id = None;
        ready(Ok(()))
    }
    fn port(&self) -> Option<u16> {
        None
    }
    fn presence(&self, server_id: Option<&str>, members: &[MemberSummary], now_iso: String) -> Value {
        presence_snapshot(server_id, members, self.lock().running, self.lock().typing_agent_id.clone(), now_iso)
    }
    fn set_local_typing(&self, agent_id: Option<String>, typing: bool) -> bool {
        let mut state = self.lock();
        let next = if typing && state.running { agent_id } else { None };
        if next == state.typing_agent_id {
            return false;
        }
        state.typing_agent_id = next;
        true
    }
}

/// `TeamApiServer.getPresence()` with no event clients: `{ serverId, members: [{ ...member, online, typingAgentId }],
/// updatedAt }`; without an identity `{ serverId: null, members: [], updatedAt }`.
pub fn presence_snapshot(
    server_id: Option<&str>,
    members: &[MemberSummary],
    server_running: bool,
    owner_typing: Option<String>,
    now_iso: String,
) -> Value {
    let mut snapshot = Map::new();
    let Some(server_id) = server_id else {
        snapshot.insert("serverId".into(), Value::Null);
        snapshot.insert("members".into(), Value::Array(Vec::new()));
        snapshot.insert("updatedAt".into(), Value::String(now_iso));
        return Value::Object(snapshot);
    };
    let owner = members.iter().find(|member| member.role == TeamRole::Owner).map(|member| member.id.clone());
    let list = members
        .iter()
        .map(|member| {
            let is_owner = owner.as_deref() == Some(member.id.as_str());
            let mut entry = member_value(member);
            entry.insert("online".into(), Value::Bool(is_owner && server_running));
            let typing = if is_owner { owner_typing.clone() } else { None };
            entry.insert("typingAgentId".into(), typing.map_or(Value::Null, Value::String));
            Value::Object(entry)
        })
        .collect();
    snapshot.insert("serverId".into(), Value::String(server_id.to_string()));
    snapshot.insert("members".into(), Value::Array(list));
    snapshot.insert("updatedAt".into(), Value::String(now_iso));
    Value::Object(snapshot)
}

/// `TeamMemberSummary` as `publicMember` makes it (key order of TypeScript).
pub fn member_value(member: &MemberSummary) -> Map<String, Value> {
    match serde_json::to_value(member) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

// ------------------------------------------------------------------------------------------------------- webrtc

/// `TeamWebRtcHostGateway`.
pub trait WebRtcGateway: Send + Sync {
    fn prepare(&self) -> BoxFuture<'_, HostResult<()>>;
    fn start(&self, host_id: String, signal_url: String, ticket: String, local_api_port: Option<u16>)
    -> BoxFuture<'_, HostResult<()>>;
    fn stop(&self) -> BoxFuture<'_, HostResult<()>>;
    fn revoke_session(&self, session_id: String) -> BoxFuture<'_, HostResult<()>>;
}

// ------------------------------------------------------------------------------------------------------ browser

/// Who holds the user control of a browser tab (`releaseUserControlHeldBy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlHolder {
    Member(String),
    Session(String),
}

pub trait BrowserControl: Send + Sync {
    /// `options.browser.releaseUserControlHeldBy(holder)`.
    fn release_user_control_held_by(&self, holder: ControlHolder);
    /// `BrowserViewGateway.revokeTeamSession(sessionId)`.
    fn revoke_view_session(&self, _session_id: String) -> BoxFuture<'_, HostResult<()>> {
        ready(Ok(()))
    }
}

/// No browser host in this process: nothing is held.
#[derive(Debug, Default)]
pub struct NoBrowser;

impl BrowserControl for NoBrowser {
    fn release_user_control_held_by(&self, _holder: ControlHolder) {}
}

// -------------------------------------------------------------------------------------------- locked screen

pub trait LockedScreenAccess: Send + Sync {
    /// `active()`: the state is `on`.
    fn active(&self) -> bool;
    /// `status()`: `{ state, platform }`.
    fn status(&self) -> BoxFuture<'_, HostResult<Value>>;
    /// `set(enabled)`.
    fn set(&self, enabled: bool) -> BoxFuture<'_, HostResult<Value>>;
}

// ------------------------------------------------------------------------------------------------ member stores

/// The stores that keep data per member and forget a removed member, plus the server audit log.
pub trait MemberStores: Send + Sync {
    /// `agentAccess.removeMember(hostId, memberId)`.
    fn forget_member_roles(&self, _host_id: &str, _member_id: &str) -> HostResult<()> {
        Ok(())
    }
    /// `agentNotificationLevels.removeMember(memberId)`.
    fn forget_notification_levels(&self, _member_id: &str) -> HostResult<()> {
        Ok(())
    }
    /// `sidebarPins.removeMember(memberId)`.
    fn forget_sidebar_pins(&self, _member_id: &str) -> HostResult<()> {
        Ok(())
    }
    /// `serverAudit.record(hostId, actor, changes)`.
    fn record_audit(&self, _host_id: &str, _actor: Option<Value>, _changes: Vec<Value>) -> HostResult<()> {
        Ok(())
    }
}

/// No per member stores in this process.
#[derive(Debug, Default)]
pub struct NoMemberStores;

impl MemberStores for NoMemberStores {}
