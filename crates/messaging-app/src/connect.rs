//! The relay installs of Slack and Discord (`slack-connect.ts`, `discord-connect.ts`) and the installs this host
//! started for another server (`relayed-messaging-installs.ts`).
//!
//! An install waits 15 minutes: `start` makes a nonce and a P-256 key, and the sign-in page gets the public half;
//! the grant comes back in a deep link and opens with the private half (`complete`). A nonce is taken once.
use base64::Engine as _;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::grant::{GrantError, GrantKey, GrantKind};

/// `PENDING_TTL_MS`.
pub const PENDING_TTL: Duration = Duration::from_secs(15 * 60);

/// `randomBytes(24).toString("base64url")`.
pub fn install_nonce() -> String {
    let mut bytes = [0u8; 24];
    if aws_lc_rs::rand::fill(&mut bytes).is_err() {
        // The system's random source failed: a UUID's random bits are still unpredictable.
        bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        bytes[16..].copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..8]);
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The installs of one platform that wait for their grant (`SlackConnect` / `DiscordConnect` without the account
/// calls, which the service makes).
pub struct PendingInstalls {
    kind: GrantKind,
    pending: Mutex<HashMap<String, (GrantKey, Instant)>>,
}

impl PendingInstalls {
    pub fn new(kind: GrantKind) -> Self {
        Self { kind, pending: Mutex::default() }
    }

    fn prune(pending: &mut HashMap<String, (GrantKey, Instant)>) {
        let now = Instant::now();
        pending.retain(|_, (_, expires)| *expires >= now);
    }

    /// The first part of `start`: a new install, kept before the account is asked. Returns the nonce and the public
    /// key for the sign-in page.
    pub fn begin(&self) -> Result<(String, String), GrantError> {
        let mut pending = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut pending);
        let nonce = install_nonce();
        let key = GrantKey::generate()?;
        let public_key = key.public_key()?;
        pending.insert(nonce.clone(), (key, Instant::now() + PENDING_TTL));
        Ok((nonce, public_key))
    }

    /// `complete`: `None` when no install of this run waits for the nonce; else the opened grant (the install is
    /// taken either way).
    pub fn complete(&self, nonce: &str, grant: &str) -> Option<Result<serde_json::Value, GrantError>> {
        let key = {
            let mut pending = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            Self::prune(&mut pending);
            pending.remove(nonce)?.0
        };
        Some(key.open(self.kind, nonce, grant))
    }

    #[cfg(test)]
    fn expire_all(&self) {
        let mut pending = self.pending.lock().unwrap();
        for (_, expires) in pending.values_mut() {
            *expires = Instant::now() - Duration::from_millis(1);
        }
    }
}

/// `RelayedPlatform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayedPlatform {
    Slack,
    Discord,
}

impl RelayedPlatform {
    /// `slack` or `discord`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Slack => "slack",
            Self::Discord => "discord",
        }
    }

    /// The platform of a deep link or a request (`slack`, `discord`).
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "slack" => Some(Self::Slack),
            "discord" => Some(Self::Discord),
            _ => None,
        }
    }
}

/// `RelayedMessagingInstalls`: which server an install that this computer opened for another server belongs to.
#[derive(Default)]
pub struct RelayedInstalls {
    pending: Mutex<HashMap<String, (String, RelayedPlatform, Instant)>>,
}

impl RelayedInstalls {
    fn prune(pending: &mut HashMap<String, (String, RelayedPlatform, Instant)>) {
        let now = Instant::now();
        pending.retain(|_, (_, _, expires)| *expires >= now);
    }

    /// `remember`.
    pub fn remember(&self, platform: RelayedPlatform, nonce: &str, server_id: &str) {
        let mut pending = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut pending);
        pending.insert(nonce.to_string(), (server_id.to_string(), platform, Instant::now() + PENDING_TTL));
    }

    /// The first part of `forward`: the server the install was opened for, taken. `None` when none waits for it on
    /// this platform.
    pub fn take(&self, platform: RelayedPlatform, nonce: &str) -> Option<String> {
        let mut pending = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut pending);
        if pending.get(nonce).map(|(_, kept, _)| *kept) != Some(platform) {
            return None;
        }
        pending.remove(nonce).map(|(server_id, _, _)| server_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grant::{SLACK_WORKSPACE, seal};
    use serde_json::json;

    #[test]
    fn an_install_completes_once() {
        let installs = PendingInstalls::new(SLACK_WORKSPACE);
        let (nonce, public_key) = installs.begin().unwrap();
        assert_eq!(nonce.len(), 32);
        let grant = json!({ "botToken": "t", "botUserId": "U", "appId": "A", "workspaceId": "T", "workspaceName": "W" });
        let sealed = seal(SLACK_WORKSPACE, &public_key, &nonce, &grant).unwrap();
        assert!(installs.complete("other", &sealed).is_none());
        assert_eq!(installs.complete(&nonce, &sealed).unwrap().unwrap(), grant);
        assert!(installs.complete(&nonce, &sealed).is_none());
    }

    #[test]
    fn an_old_install_is_gone() {
        let installs = PendingInstalls::new(SLACK_WORKSPACE);
        let (nonce, public_key) = installs.begin().unwrap();
        installs.expire_all();
        let sealed = seal(SLACK_WORKSPACE, &public_key, &nonce, &json!({})).unwrap();
        assert!(installs.complete(&nonce, &sealed).is_none());
    }

    #[test]
    fn a_relayed_install_belongs_to_its_platform() {
        let relayed = RelayedInstalls::default();
        relayed.remember(RelayedPlatform::Slack, "n1", "server-1");
        assert_eq!(relayed.take(RelayedPlatform::Discord, "n1"), None);
        assert_eq!(relayed.take(RelayedPlatform::Slack, "n1").as_deref(), Some("server-1"));
        assert_eq!(relayed.take(RelayedPlatform::Slack, "n1"), None);
    }
}
