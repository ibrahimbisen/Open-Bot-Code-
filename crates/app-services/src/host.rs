//! The Team host of this computer (`HostService` of `src/main/host-service.ts`) as the other channel groups use it.
//!
//! Owner: SRV2 (`host`, `events`; `crates/host`). The `host:*` channels are the owner's own. The methods here are
//! those that other groups call: AUTH (`account-handlers.ts`: configure, status, start, mobile connect, registration),
//! HOSTADMIN (`host-admin-handlers.ts`: identity, key rotation), the server mode and the local server child.
//!
//! Not ready (the defaults, [`NotReadyHost`]): no mobile connect host, and every other call fails with
//! [`ServiceError::not_ready`]. The status is not made up: `initialHostStatus` needs the team identity, which only the
//! owner's `TeamStore` reads.
use crate::ServiceError;
use async_trait::async_trait;
use serde_json::Value;

fn not_ready<T>() -> Result<T, ServiceError> {
    Err(ServiceError::not_ready())
}

#[async_trait]
#[allow(unused_variables)]
pub trait HostService: Send + Sync {
    /// `getStatus(): HostStatus`.
    async fn get_status(&self) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `configure(input: ConfigureHostInput, background?): HostStatus`.
    async fn configure(&self, input: Value, background: bool) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `start(automatic?): HostStatus`.
    async fn start(&self, automatic: bool) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `startLoopbackOnly(): HostStatus` (the local server child).
    async fn start_loopback_only(&self) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `getMobileConnectHost(): { hostId, fingerprint } | null`. Not ready: none.
    async fn get_mobile_connect_host(&self) -> Option<Value> {
        None
    }

    /// `conversationSender(): ConversationMessageSender | undefined`: the person at this app as the sender of a
    /// message (`undefined` when nobody is signed in). Not ready: none.
    async fn conversation_sender(&self) -> Option<Value> {
        None
    }

    /// `refreshRegistration()`.
    async fn refresh_registration(&self) -> Result<(), ServiceError> {
        not_ready()
    }

    /// `updateIdentity(input: UpdateHostIdentityInput): HostStatus`.
    async fn update_identity(&self, input: Value) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `rotateIdentityKey(): HostStatus`.
    async fn rotate_identity_key(&self) -> Result<Value, ServiceError> {
        not_ready()
    }

    /// `applyAccountDirectory(members: RemoteDirectoryMember[])`.
    async fn apply_account_directory(&self, members: Vec<Value>) -> Result<(), ServiceError> {
        not_ready()
    }
}

/// The host before its owner installs it.
pub struct NotReadyHost;

impl HostService for NotReadyHost {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_methods_are_methods_of_the_typescript_host_service() {
        let source =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/host-service.ts")).unwrap();
        for name in [
            "getStatus",
            "configure",
            "start",
            "startLoopbackOnly",
            "getMobileConnectHost",
            "conversationSender",
            "refreshRegistration",
            "updateIdentity",
            "rotateIdentityKey",
            "applyAccountDirectory",
        ] {
            let defined = [format!("  {name}("), format!("  readonly {name} =")];
            assert!(defined.iter().any(|needle| source.contains(needle.as_str())), "{name}");
        }
    }

    #[tokio::test]
    async fn the_not_ready_host_refuses_and_has_no_mobile_connect_host() {
        assert_eq!(NotReadyHost.rotate_identity_key().await, Err(ServiceError::not_ready()));
        assert_eq!(NotReadyHost.get_mobile_connect_host().await, None);
        assert_eq!(NotReadyHost.conversation_sender().await, None);
    }
}
