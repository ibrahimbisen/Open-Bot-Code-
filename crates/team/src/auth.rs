//! The authorization layer of the Team API: bearer tokens, sessions, member roles, per-agent access
//! levels, the sign-in rate limit and the audit log.
//!
//! Sources: `src/main/team-api/request-helpers.ts` (`bearerToken`, `requireAdmin`, `requireOwner`,
//! `requireAgentLevel`), `team-store.ts` (`hashToken`, `authenticateSession`), `agent-access-store.ts`
//! (`agentAccessLevel`), `team-api-server.ts` (`#checkRate`), `server-audit-store.ts`.
//! Error texts are the English source strings of `packages/i18n` (`error.team.*`).

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::HttpError;

pub const MSG_AUTHENTICATION_REQUIRED: &str = "Authentication required.";
pub const MSG_AGENT_NOT_FOUND: &str = "Agent not found.";
pub const MSG_ADMIN_REQUIRED: &str = "Administrator access is required.";
pub const MSG_OWNER_REQUIRED: &str = "Only the owner of this server can do this.";
pub const MSG_AGENT_VIEW_ONLY: &str = "You can only view this agent.";
pub const MSG_AGENT_MANAGE_DENIED: &str = "You cannot change this agent.";
pub const MSG_TOO_MANY_SIGN_IN_ATTEMPTS: &str = "Too many sign-in attempts. Try again later.";
pub const MSG_SERVER_AUDIT_UNSUPPORTED: &str = "The audit log is not supported by this connection.";
pub const MSG_REQUEST_TOO_LARGE: &str = "Request body is too large.";

/// `bearerToken`: `Bearer ` and 20 to 512 characters of `A-Za-z0-9_-`.
pub fn bearer_token(header: Option<&str>) -> Option<String> {
    let token = header?.strip_prefix("Bearer ")?;
    let ok = (20..=512).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then(|| token.to_string())
}

/// `hashToken`: the sessions are stored as the SHA-256 of the token, base64url without padding.
pub fn hash_token(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

/// `safeTextEqual`: compares in constant time.
pub fn safe_text_equal(left: &str, right: &str) -> bool {
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

// ------------------------------------------------------------------------ roles

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamRole {
    Owner,
    Admin,
    Member,
}

/// `canAdministerServer`: owners and admins.
pub fn can_administer_server(role: Option<TeamRole>) -> bool {
    matches!(role, Some(TeamRole::Owner | TeamRole::Admin))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentAccessLevel {
    None,
    View,
    Chat,
    Manage,
}

impl AgentAccessLevel {
    /// `agentAccessRank`.
    pub fn rank(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessMember {
    pub id: String,
    pub role: TeamRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAccessRole {
    pub id: String,
    pub name: String,
    pub agents: HashMap<String, AgentAccessLevel>,
    #[serde(rename = "memberIds")]
    pub member_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AgentAccessState {
    pub revision: u64,
    pub everyone: HashMap<String, AgentAccessLevel>,
    pub roles: Vec<AgentAccessRole>,
    /// The member who created each agent: that member always manages it.
    #[serde(default)]
    pub owners: Option<HashMap<String, String>>,
}

/// The access state of a server, or `Closed` when the host has no state to read (members then see nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentAccess {
    Closed,
    Open(AgentAccessState),
}

/// `agentAccessLevel`: owners and admins manage everything; a member gets the best of the
/// "everyone" level, the levels of the roles they hold, and `manage` for agents they created.
pub fn agent_access_level(state: &AgentAccess, member: &AccessMember, agent_id: &str) -> AgentAccessLevel {
    if member.role != TeamRole::Member {
        return AgentAccessLevel::Manage;
    }
    let AgentAccess::Open(state) = state else { return AgentAccessLevel::None };
    if state.owners.as_ref().and_then(|owners| owners.get(agent_id)).is_some_and(|owner| owner == &member.id) {
        return AgentAccessLevel::Manage;
    }
    let mut level = state.everyone.get(agent_id).copied().unwrap_or(AgentAccessLevel::None);
    for role in &state.roles {
        if level == AgentAccessLevel::Manage {
            break;
        }
        if !role.member_ids.contains(&member.id) {
            continue;
        }
        if let Some(granted) = role.agents.get(agent_id)
            && granted.rank() > level.rank()
        {
            level = *granted;
        }
    }
    level
}

pub fn require_admin(role: TeamRole) -> Result<(), HttpError> {
    if can_administer_server(Some(role)) { Ok(()) } else { Err(HttpError::new(403, MSG_ADMIN_REQUIRED)) }
}

pub fn require_owner(role: TeamRole) -> Result<(), HttpError> {
    if role == TeamRole::Owner { Ok(()) } else { Err(HttpError::new(403, MSG_OWNER_REQUIRED)) }
}

/// `requireAgentLevel`: an agent the member cannot see answers 404, so the answer does not show it exists.
pub fn require_agent_level(level: AgentAccessLevel, required: AgentAccessLevel) -> Result<(), HttpError> {
    if level.rank() >= required.rank() {
        return Ok(());
    }
    if level == AgentAccessLevel::None {
        return Err(HttpError::new(404, MSG_AGENT_NOT_FOUND));
    }
    Err(HttpError::new(
        403,
        if required == AgentAccessLevel::Manage { MSG_AGENT_MANAGE_DENIED } else { MSG_AGENT_VIEW_ONLY },
    ))
}

// --------------------------------------------------------------------- sessions

/// What a member looks like to the routes (`TeamMemberSummary`, the parts the auth layer reads).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMember {
    pub id: String,
    pub username: String,
    pub name: Option<String>,
    pub role: TeamRole,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedSession {
    pub member: TeamMember,
    pub session_id: String,
    /// RFC 3339 text, as the host stores it.
    pub session_expires_at: String,
}

/// `TeamStore.authenticateSession`: the one question the auth layer asks of the member store.
pub trait SessionStore: Send + Sync {
    fn authenticate_session(&self, token: &str) -> Option<AuthenticatedSession>;
}

#[derive(Debug, Clone)]
pub struct StoredSession {
    pub id: String,
    pub member_id: String,
    pub token_hash: String,
    pub expires_at: String,
}

/// An in-memory store with the same rules as `TeamStore.authenticateSession`: remote (WebRTC) sessions
/// first, then stored sessions; the session must not be expired and the member must not be disabled.
pub struct MemorySessionStore {
    pub members: Vec<TeamMember>,
    pub sessions: Vec<StoredSession>,
    pub remote_sessions: HashMap<String, AuthenticatedSession>,
    pub now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
}

/// `Date.parse` (the stored times are `toISOString` texts; `NaN` is `None`).
fn parse_time_ms(text: &str) -> Option<i64> {
    crate::jsdate::parse(text).map(|ms| ms as i64)
}

impl MemorySessionStore {
    pub fn new(now_ms: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self { members: Vec::new(), sessions: Vec::new(), remote_sessions: HashMap::new(), now_ms: Box::new(now_ms) }
    }

    /// Adds a session for a token and returns its id.
    pub fn add_session(&mut self, token: &str, member_id: &str, expires_at: &str) -> String {
        let id = format!("session-{}", self.sessions.len() + 1);
        self.sessions.push(StoredSession {
            id: id.clone(),
            member_id: member_id.to_string(),
            token_hash: hash_token(token),
            expires_at: expires_at.to_string(),
        });
        id
    }
}

impl SessionStore for MemorySessionStore {
    fn authenticate_session(&self, token: &str) -> Option<AuthenticatedSession> {
        if token.is_empty() {
            return None;
        }
        let hash = hash_token(token);
        let now = (self.now_ms)();
        if let Some(remote) = self.remote_sessions.get(&hash)
            && parse_time_ms(&remote.session_expires_at).is_some_and(|at| at > now)
        {
            return Some(remote.clone());
        }
        let session = self
            .sessions
            .iter()
            .find(|s| parse_time_ms(&s.expires_at).is_some_and(|at| at > now) && safe_text_equal(&s.token_hash, &hash))?;
        let member = self.members.iter().find(|m| m.id == session.member_id && !m.disabled)?;
        Some(AuthenticatedSession {
            member: member.clone(),
            session_id: session.id.clone(),
            session_expires_at: session.expires_at.clone(),
        })
    }
}

// ----------------------------------------------------------------- rate limiting

pub const RATE_LIMIT_WINDOW_MS: i64 = 15 * 60 * 1_000;
pub const RATE_LIMIT_SWEEP_MS: i64 = 60_000;
pub const RATE_LIMIT_ATTEMPTS: u32 = 5;
pub const RATE_LIMIT_CAPACITY: usize = 10_000;

/// The sign-in limiter of `#checkRate`: 5 attempts per source and user name in 15 minutes.
/// The caller passes the clock, so tests do not wait.
pub struct RateLimiter {
    entries: HashMap<String, (u32, i64)>,
    next_sweep_at: i64,
    capacity: usize,
}

impl RateLimiter {
    pub fn new(capacity: usize) -> Self {
        Self { entries: HashMap::new(), next_sweep_at: 0, capacity }
    }

    pub fn check(&mut self, source: &str, username: &str, now: i64) -> Result<(), HttpError> {
        // `username.trim().toLowerCase()`: JS trim (U+FEFF goes, U+0085 stays), as `TeamStore::login` reads the name.
        let key = format!("{source}:{}", crate::js::js_trim(username).to_lowercase());
        self.prune(now, self.entries.len() >= self.capacity);
        let too_many = || HttpError::new(429, MSG_TOO_MANY_SIGN_IN_ATTEMPTS);
        match self.entries.get_mut(&key) {
            Some((attempts, reset_at)) if *reset_at > now => {
                *attempts += 1;
                if *attempts > RATE_LIMIT_ATTEMPTS { Err(too_many()) } else { Ok(()) }
            }
            current => {
                if current.is_none() && self.entries.len() >= self.capacity {
                    return Err(too_many());
                }
                self.entries.insert(key, (1, now + RATE_LIMIT_WINDOW_MS));
                Ok(())
            }
        }
    }

    fn prune(&mut self, now: i64, force: bool) {
        if !force && now < self.next_sweep_at {
            return;
        }
        self.entries.retain(|_, (_, reset_at)| *reset_at > now);
        self.next_sweep_at = now + RATE_LIMIT_SWEEP_MS;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// `#rateLimitSource`: a peer on a WebRTC session counts under that session, else under its address.
pub fn rate_limit_source(
    address: &str,
    webrtc_session_header: Option<&str>,
    authenticated_session_id: Option<&str>,
) -> String {
    match (webrtc_session_header, authenticated_session_id) {
        (Some(header), Some(id)) if header == id => format!("webrtc:{header}"),
        _ => address.to_string(),
    }
}

// ----------------------------------------------------------------------- audit

pub const SERVER_AUDIT_ENTRY_LIMIT: usize = 500;

/// A change record. The `change` is kept as JSON because older hosts may hold kinds this one does not know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub at: String,
    pub actor: Option<Value>,
    pub change: Value,
}

/// `ServerAuditStore.read` and `record`, in memory (the file store keeps the same list per server).
#[derive(Default)]
pub struct AuditLog {
    servers: HashMap<String, Vec<AuditEntry>>,
}

impl AuditLog {
    pub fn read(&self, server_id: &str) -> Vec<AuditEntry> {
        self.servers.get(server_id).cloned().unwrap_or_default()
    }

    /// Adds entries (newest first), keeps the newest 500. `ids_and_times` come from the caller.
    pub fn record(&mut self, server_id: &str, entries: Vec<AuditEntry>) {
        if entries.is_empty() {
            return;
        }
        let mut all: Vec<AuditEntry> = entries.into_iter().rev().collect();
        all.extend(self.servers.remove(server_id).unwrap_or_default());
        // Stable sort, newest first; an entry with an unreadable time keeps its place.
        all.sort_by(|left, right| match (parse_time_ms(&left.at), parse_time_ms(&right.at)) {
            (Some(l), Some(r)) => r.cmp(&l),
            _ => std::cmp::Ordering::Equal,
        });
        all.truncate(SERVER_AUDIT_ENTRY_LIMIT);
        self.servers.insert(server_id.to_string(), all);
    }
}
