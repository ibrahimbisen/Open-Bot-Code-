//! The parts of the app that the service uses when the app wires them (`InstanceTransferOptions.serverIdentity`,
//! `.serverPreferences`, `.ownerMemberId` in `instance-transfer-service.ts`). Each one is optional, as in the TS:
//! without it the step is left out.
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::ports::Outcome;

/// The logo of the server: a file and its type.
pub struct ServerLogo {
    pub path: PathBuf,
    pub mime_type: String,
}

/// `serverIdentity.read()`: the name and the logo of this server.
pub struct ServerIdentity {
    pub name: String,
    pub logo: Option<ServerLogo>,
}

/// `options.serverIdentity` (`read`, `save(UpdateHostIdentityInput)`).
#[async_trait]
pub trait ServerIdentityPort: Send + Sync {
    fn read(&self) -> Option<ServerIdentity>;
    /// `save(input)`: `{ serverName, logo?: { mimeType, bytes } }` as JSON (`bytes` as a number array).
    async fn save(&self, input: Value) -> Outcome<Value>;
}

/// `TransferServerPreferencePort`: one `Preference<T>` per key, by key name. `set` parses the value as the
/// TS `savers` do (`parseServerPersonality`, `parseAgentDefaults`, ...) and saves it; an invalid value fails.
#[async_trait]
pub trait ServerPreferencePort: Send + Sync {
    fn get(&self, key: &str) -> Value;
    async fn set(&self, key: &str, value: Value) -> Outcome<()>;
}

type OwnerMember = dyn Fn() -> Option<String> + Send + Sync;

/// What the app adds to the service.
#[derive(Default, Clone)]
pub struct TransferExtras {
    pub server_identity: Option<Arc<dyn ServerIdentityPort>>,
    pub server_preferences: Option<Arc<dyn ServerPreferencePort>>,
    pub owner_member_id: Option<Arc<OwnerMember>>,
}

impl TransferExtras {
    /// `#isOwner(person)`: this computer, or the owner member of the server.
    pub fn is_owner(&self, person: Option<&str>) -> bool {
        let Some(person) = person else { return true };
        if person == crate::service::LOCAL_OWNER {
            return true;
        }
        !person.is_empty() && self.owner_member_id.as_ref().and_then(|owner| owner()).as_deref() == Some(person)
    }
}
