//! The parts of the app that other streams own, as the TypeScript manager and handlers receive them.
//!
//! Each port has a default that answers as Electron does without that part, so the channels work before the owner
//! binds its service: [`TeamFileHost`] reads this computer's team identity (`codebot-team-server-v2.json`) for the
//! local server entry, [`SignedOutAccount`] is the account with no one signed in, [`NoLocalServers`] has no servers
//! on this computer.
use crate::error::{Failure, Outcome, reference_from};
use crate::texts::text;
use serde_json::{Value, json};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

/// A boxed future of a port.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A listener of a port's events.
pub type Listener = Arc<dyn Fn(Value) + Send + Sync>;

/// `HostService` (SRV2, `codebot-host`): the local server's status and the `local` branches of the handlers.
pub trait LocalHost: Send + Sync {
    /// `getStatus()` (`HostStatus`).
    fn status(&self) -> Value;
    /// `teamStore.getIdentity()?.serverId` (`getLocalHostId`).
    fn local_host_id(&self) -> Option<String>;
    /// Calls `listener` with the new `HostStatus` on each `changed` event of the host.
    fn on_status(&self, listener: Listener);
    /// Calls `listener` with `(kind, value)` for the host events `presence` (a `TeamPresenceSnapshot`),
    /// `directMessage` and `directTyping`.
    fn on_realtime(&self, listener: Arc<dyn Fn(&str, Value) + Send + Sync>);
    /// `getPresence()`.
    fn presence(&self) -> Fut<'_, Outcome<Value>>;
    /// `setTyping(input)`.
    fn set_typing(&self, input: Value) -> Fut<'_, Outcome<()>>;
    fn list_direct_threads(&self) -> Fut<'_, Outcome<Value>>;
    fn read_direct_conversation(&self, member_id: String) -> Fut<'_, Outcome<Value>>;
    fn read_direct_conversation_page(&self, member_id: String, anchor: Value, limit: i64) -> Fut<'_, Outcome<Value>>;
    fn send_direct_message(&self, input: Value) -> Fut<'_, Outcome<Value>>;
    fn mark_direct_read(&self, input: Value) -> Fut<'_, Outcome<Value>>;
    fn set_direct_typing(&self, input: Value) -> Fut<'_, Outcome<()>>;
    /// `checkRemoteDesktopSetup()`.
    fn check_remote_desktop_setup(&self) -> Fut<'_, Outcome<Value>>;
    /// `openRemoteDesktopSetup(action)`.
    fn open_remote_desktop_setup(&self, action: String) -> Fut<'_, Outcome<Value>>;
    /// `testLocalRemoteDesktop(sessionId, action)`.
    fn test_local_remote_desktop(&self, session_id: Option<String>, action: String) -> Fut<'_, Outcome<Value>>;
}

/// The error of a call that needs a service that is not bound yet (`error.app.notReady`).
pub fn not_ready() -> Failure {
    Failure::text("error.app.notReady")
}

/// `initialHostStatus(identity, false)` (`host-service.ts`).
pub fn initial_host_status(identity: Option<&codebot_team::store::TeamIdentity>) -> Value {
    json!({
        "phase": if identity.is_some() { "idle" } else { "unconfigured" },
        "configured": identity.is_some(),
        "enabledOnLaunch": identity.is_some_and(|identity| identity.enabled_on_launch),
        "serverId": identity.map(|identity| identity.server_id.clone()),
        "serverName": identity.map(|identity| identity.server_name.clone()),
        "logoUrl": identity
            .and_then(|identity| identity.logo_version.as_deref())
            .filter(|version| !version.is_empty())
            .map(|version| format!("codebot-server-logo://local/logo?v={}", crate::urls::encode_uri_component(version))),
        "appearance": identity.and_then(|identity| identity.appearance.clone()),
        "apiUrl": null,
        "apiOnline": false,
        "remoteDesktopReady": false,
        "remoteDesktopScreenRecordingDenied": false,
        "remoteDesktopNeedsX11Session": false,
        "remoteDesktopUnattended": false,
        "remoteDesktopActiveSessions": 0,
        "remoteDesktopMaxSessions": 4,
        "message": null,
    })
}

/// The local host until SRV2's `HostService` is bound: the status of a host that has not started, from this
/// computer's team identity (read only); every other call answers `error.app.notReady`.
pub struct TeamFileHost {
    path: Option<PathBuf>,
}

impl TeamFileHost {
    pub fn new(user_data: Option<PathBuf>) -> Self {
        Self { path: user_data.map(|folder| folder.join(codebot_team::store::TEAM_STORE_FILE)) }
    }

    fn identity(&self) -> Option<codebot_team::store::TeamIdentity> {
        let path = self.path.as_ref()?;
        let mut store = codebot_team::store::TeamStore::open(path.clone());
        store.load_read_only();
        store.identity()
    }
}

impl LocalHost for TeamFileHost {
    fn status(&self) -> Value {
        initial_host_status(self.identity().as_ref())
    }
    fn local_host_id(&self) -> Option<String> {
        self.identity().map(|identity| identity.server_id)
    }
    fn on_status(&self, _listener: Listener) {}
    fn on_realtime(&self, _listener: Arc<dyn Fn(&str, Value) + Send + Sync>) {}
    fn presence(&self) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn set_typing(&self, _input: Value) -> Fut<'_, Outcome<()>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn list_direct_threads(&self) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn read_direct_conversation(&self, _member_id: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn read_direct_conversation_page(&self, _member_id: String, _anchor: Value, _limit: i64) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn send_direct_message(&self, _input: Value) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn mark_direct_read(&self, _input: Value) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn set_direct_typing(&self, _input: Value) -> Fut<'_, Outcome<()>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn check_remote_desktop_setup(&self) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn open_remote_desktop_setup(&self, _action: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
    fn test_local_remote_desktop(&self, _session_id: Option<String>, _action: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(not_ready()) })
    }
}

/// The input of `sendTeamInviteEmail`.
#[derive(Debug, Clone, PartialEq)]
pub struct InviteEmail {
    pub email: String,
    pub server_name: String,
    pub invite_url: String,
    pub role: String,
}

/// `CentralAuthManager` (AUTH, `codebot_account::CentralAuth`): the calls of the manager (`CentralAccountSession`)
/// and of the owner transfer handlers.
pub trait CentralAccount: Send + Sync {
    /// `createTeamAuthTicket(serverId)`.
    fn create_team_auth_ticket(&self, server_id: String) -> Fut<'_, Outcome<String>>;
    /// `getSignedInUser().email`.
    fn email(&self) -> Outcome<String>;
    /// `sendTeamInviteEmail(input)`; `None`: the app cannot send email (`error.remote.emailDeliveryUnavailable`).
    fn send_team_invite_email(&self, input: InviteEmail) -> Option<Fut<'_, Outcome<()>>>;
    /// `pendingOwnerTransfer(hostId)` (`OwnerTransfer | null`).
    fn pending_owner_transfer(&self, host_id: String) -> Fut<'_, Outcome<Value>>;
    /// `startOwnerTransfer(hostId, email)`.
    fn start_owner_transfer(&self, host_id: String, email: String) -> Fut<'_, Outcome<Value>>;
    /// `cancelOwnerTransfer(hostId)`.
    fn cancel_owner_transfer(&self, host_id: String) -> Fut<'_, Outcome<Value>>;
    /// `forwardOwnerTransfersChanged` (the manager's `directoryInvalidated`).
    fn owner_transfers_changed(&self);
}

/// `AuthApiError(401, "unauthorized", sourceText("error.auth.signInFirst"))`.
pub fn signed_out() -> Failure {
    Failure::Referenced { message: text("error.auth.signInFirst"), reference: reference_from(&["http", "401", "unauthorized"]) }
}

/// The account with no one signed in.
pub struct SignedOutAccount;

impl CentralAccount for SignedOutAccount {
    fn create_team_auth_ticket(&self, _server_id: String) -> Fut<'_, Outcome<String>> {
        Box::pin(async { Err(signed_out()) })
    }
    fn email(&self) -> Outcome<String> {
        Err(signed_out())
    }
    fn send_team_invite_email(&self, _input: InviteEmail) -> Option<Fut<'_, Outcome<()>>> {
        Some(Box::pin(async { Err(signed_out()) }))
    }
    fn pending_owner_transfer(&self, _host_id: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(signed_out()) })
    }
    fn start_owner_transfer(&self, _host_id: String, _email: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(signed_out()) })
    }
    fn cancel_owner_transfer(&self, _host_id: String) -> Fut<'_, Outcome<Value>> {
        Box::pin(async { Err(signed_out()) })
    }
    fn owner_transfers_changed(&self) {}
}

/// `LocalServers` (the servers that run on this computer, `local-servers.ts`).
pub trait LocalServers: Send + Sync {
    /// `startStopped(serverId)`: the summary of a stopped server of this computer that was started, else `None`.
    fn start_stopped(&self, server_id: String) -> Fut<'_, Outcome<Option<Value>>>;
}

/// No servers on this computer (Electron's `localServers` is `null` in a server child).
pub struct NoLocalServers;

impl LocalServers for NoLocalServers {
    fn start_stopped(&self, _server_id: String) -> Fut<'_, Outcome<Option<Value>>> {
        Box::pin(async { Ok(None) })
    }
}

/// `LocalNotificationLevels` (the owner's entry of `AgentNotificationLevelStore`).
pub trait LocalNotificationLevels: Send + Sync {
    /// `snapshot()`: `{ server, agents }`.
    fn snapshot(&self) -> Value;
    /// `setServer(level)`.
    fn set_server(&self, level: Option<String>) -> Fut<'_, Outcome<Value>>;
    /// `subscribe(listener)`.
    fn subscribe(&self, listener: Arc<dyn Fn() + Send + Sync>);
}

/// `EMPTY_AGENT_NOTIFICATION_LEVELS`.
pub fn empty_levels() -> Value {
    json!({ "server": null, "agents": [] })
}
