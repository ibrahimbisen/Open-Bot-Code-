//! `startLocalServerChild` and the publisher of `application-services.ts`: the start of the child and the control
//! commands.
//!
//! The start: a new team named after the server with the owner `owner` and the secret as password (only when the data
//! folder has no team yet), the Team API on a loopback port (`startLoopbackOnly`), then the control commands are read
//! and the READY line is written. Control lines that come before that are dropped (Electron's control stream flows
//! from the start with no line reader; [`Commands`]).
//!
//! The commands: `marketplace` and `members-unavailable` answer the relays; `members` answers an open members request,
//! or else the host applies the account directory; `publish` and `unpublish` run one at a time, in the order they came.
//! A failed command is logged ("The server on this computer did not ...").
use crate::marketplace::ChildMarketplace;
use crate::members::ChildMembers;
use crate::protocol::{
    ChildEnvironment, Command, MARKETPLACE_TIMEOUT, MEMBERS_TIMEOUT, OWNER_USERNAME, Ready, TEXT_IDENTITY_UNAVAILABLE,
    TEXT_NO_IDENTITY, format_members_request, format_ready, parse_command,
};
use async_trait::async_trait;
use codebot_app_services::{AppServices, AuthRequest, ParentApp, ServiceError};
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;

/// Writes one line to the desktop app (the child's stdout).
pub type Write = Arc<dyn Fn(String) + Send + Sync>;

/// The control lines on their way to the command reader. Until [`start_child`] opens it, a line is dropped.
#[derive(Clone, Default)]
pub struct Commands(Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>);

impl Commands {
    /// One control line (the control reader calls this for every line).
    pub fn deliver(&self, line: String) {
        if let Some(sender) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            let _ = sender.send(line);
        }
    }

    /// `readCommands(onLine)`: from now on the lines reach the returned receiver.
    fn open(&self) -> mpsc::UnboundedReceiver<String> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        receiver
    }
}

/// The two relays of the child to the desktop app (`LocalServerMembers`, `LocalServerMarketplace`).
#[derive(Clone)]
pub struct Relays {
    pub members: Arc<ChildMembers>,
    pub marketplace: Arc<ChildMarketplace>,
}

impl Relays {
    /// The relays that write their requests with `write` (30 s for the members, 60 s for a marketplace read).
    pub fn new(write: &Write) -> Self {
        Self::with_timeouts(write, MEMBERS_TIMEOUT, MARKETPLACE_TIMEOUT)
    }

    /// The same with other time limits (tests).
    pub fn with_timeouts(write: &Write, members: Duration, marketplace: Duration) -> Self {
        let members_write = Arc::clone(write);
        let marketplace_write = Arc::clone(write);
        Self {
            members: Arc::new(ChildMembers::with_timeout(move || members_write(format_members_request()), members)),
            marketplace: Arc::new(ChildMarketplace::with_timeout(move |line| marketplace_write(line), marketplace)),
        }
    }
}

/// The relays as the desktop app of the child's services (`AppServices::install_parent`): the marketplace reads of
/// the skill, agent and template services and the connect starts, and the host's `listRemoteMembers`.
#[async_trait]
impl ParentApp for Relays {
    async fn request_authorized(&self, path: &str, init: AuthRequest) -> Result<Value, ServiceError> {
        self.marketplace.request_authorized(path, &init).await
    }

    async fn download_authorized(&self, path: &str) -> Result<Vec<u8>, ServiceError> {
        self.marketplace.download_authorized(path).await
    }

    async fn list_members(&self) -> Result<Vec<Value>, ServiceError> {
        self.members.list().await
    }
}

fn text_field(identity: &Value, name: &str) -> Option<String> {
    identity.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// `startLocalServerChild`: gives the READY values once the line is written.
pub async fn start_child(
    services: &AppServices,
    environment: &ChildEnvironment,
    relays: &Relays,
    commands: &Commands,
    write: &Write,
) -> Result<Ready, ServiceError> {
    if !services.host().team_configured().await {
        services.host().configure_team(&environment.server_name, OWNER_USERNAME, &environment.owner_secret).await?;
    }
    let status = services.host().start_loopback_only().await?;
    let identity = services.host().team_identity().await;
    let owner_member_id = services.host().team_owner_member_id().await.filter(|id| !id.is_empty());
    let api_url = status.get("apiUrl").and_then(Value::as_str).filter(|url| !url.is_empty()).map(str::to_owned);
    let ready = identity.zip(api_url).zip(owner_member_id).and_then(|((identity, api_url), owner_member_id)| {
        Some(Ready {
            server_id: text_field(&identity, "serverId")?,
            server_name: text_field(&identity, "serverName")?,
            api_url,
            fingerprint: text_field(&identity, "fingerprint")?,
            public_key: text_field(&identity, "publicKey")?,
            owner_member_id,
        })
    });
    let Some(ready) = ready else { return Err(ServiceError::new(TEXT_NO_IDENTITY)) };
    tokio::spawn(read_commands(services.clone(), relays.clone(), commands.open()));
    write(format_ready(&ready));
    Ok(ready)
}

/// The command handler of `startLocalServerChild`.
async fn read_commands(services: AppServices, relays: Relays, mut lines: mpsc::UnboundedReceiver<String>) {
    let (publications, queue) = mpsc::unbounded_channel();
    tokio::spawn(publish_in_order(services.clone(), queue));
    while let Some(line) = lines.recv().await {
        let Some(command) = parse_command(&line) else { continue };
        match command {
            Command::Marketplace(answer) => {
                relays.marketplace.answer(answer);
            }
            Command::MembersUnavailable => {
                relays.members.answer(None);
            }
            Command::Members(members) => {
                if relays.members.answer(Some(members.clone())) {
                    continue;
                }
                let host = services.host();
                tokio::spawn(async move {
                    if let Err(error) = host.apply_account_directory(members).await {
                        tracing::warn!(%error, "The server on this computer did not apply the account directory.");
                    }
                });
            }
            command @ (Command::Publish { .. } | Command::Unpublish) => {
                let _ = publications.send(command);
            }
        }
    }
}

/// `commands.withPermit(...)`: one publish or unpublish at a time, in order.
async fn publish_in_order(services: AppServices, mut queue: mpsc::UnboundedReceiver<Command>) {
    while let Some(command) = queue.recv().await {
        let kind = command.kind();
        let outcome = match command {
            Command::Publish { machine_token } => publish(&services, machine_token).await,
            Command::Unpublish => unpublish(&services).await,
            _ => continue,
        };
        if let Err(error) = outcome {
            tracing::warn!(%error, "The server on this computer did not {kind}.");
        }
    }
}

/// `publisher.publish(machineToken)`. Electron also registers the token as a secret of its log redaction
/// (`registerSecretValue`); the Rust logs have no such list, and nothing here logs the token.
pub async fn publish(services: &AppServices, machine_token: String) -> Result<(), ServiceError> {
    let Some(server_id) = services.host().team_server_id().await else {
        return Err(ServiceError::new(TEXT_IDENTITY_UNAVAILABLE));
    };
    services.account().use_host_credential(&server_id, Some(machine_token)).await;
    services.host().reconnect_signal_ingress().await;
    services.host().refresh_webhook_principal(true).await;
    services.host().publish_local_server().await
}

/// `publisher.unpublish()`: the credential is dropped whatever the host answered.
pub async fn unpublish(services: &AppServices) -> Result<(), ServiceError> {
    let outcome = services.host().unpublish_local_server().await;
    if let Some(server_id) = services.host().team_server_id().await {
        services.account().use_host_credential(&server_id, None).await;
    }
    services.host().refresh_webhook_principal(false).await;
    services.host().reconnect_signal_ingress().await;
    outcome
}
