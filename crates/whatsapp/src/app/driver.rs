//! Port of `whatsapp-driver.ts` and `createWhatsAppTransport`: the messaging driver of WhatsApp connections. The
//! credentials hold the device store's id and key; the adapter opens the store on first use.
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use codebot_messaging::types::{
    AdapterError, ConnectionIdentity, ConnectionState, DriverOptions, MessagingAdapter, MessagingDriver,
    MessagingTransport, Platform,
};

use super::adapter::WhatsAppAdapter;
use super::archive::{MediaSource, WhatsAppArchive, WhatsAppHistory};
use super::number::{whatsapp_credentials, whatsapp_identity, WhatsAppCredentials, WhatsAppIdentity};
use super::runtime::WhatsAppRuntime;
use super::transport::WhatsAppTransport;
use crate::message::WaMessage;
use crate::session::WhatsAppSession;
use crate::store::StoreError;

#[async_trait]
impl MediaSource for WhatsAppSession {
    async fn download_media(&self, message: &WaMessage, max_bytes: u64) -> Result<Vec<u8>, String> {
        WhatsAppSession::download_media(self, message, max_bytes).await
    }
}

/// `whatsAppDriver`.
pub struct WhatsAppDriver {
    runtime: Arc<WhatsAppRuntime>,
}

impl WhatsAppDriver {
    pub fn new(runtime: Arc<WhatsAppRuntime>) -> Self {
        WhatsAppDriver { runtime }
    }

    pub fn runtime(&self) -> &Arc<WhatsAppRuntime> {
        &self.runtime
    }
}

/// A store that cannot be opened, as the adapter error the service reads.
pub fn open_error(error: StoreError) -> AdapterError {
    match error {
        StoreError::Unreadable => AdapterError::Connection(ConnectionState::InvalidToken),
        other => AdapterError::Other(other.to_string()),
    }
}

/// `createWhatsAppTransport`: opens the connection, attaches the archive of its history (and runs its downloads).
pub fn create_transport(
    runtime: &Arc<WhatsAppRuntime>,
    credentials: &WhatsAppCredentials,
    identity: &ConnectionIdentity,
) -> Result<Arc<WhatsAppTransport>, AdapterError> {
    let history = runtime.policy().history(&identity.workspace_id);
    create_transport_with(runtime, credentials, identity, history)
}

/// [`create_transport`] with the history given (the app bridge gets it from the TypeScript service).
pub fn create_transport_with(
    runtime: &Arc<WhatsAppRuntime>,
    credentials: &WhatsAppCredentials,
    identity: &ConnectionIdentity,
    history: Option<WhatsAppHistory>,
) -> Result<Arc<WhatsAppTransport>, AdapterError> {
    let handle = runtime.open(&credentials.store_id, &credentials.store_key, false).map_err(open_error)?;
    let me = whatsapp_identity(handle.store.creds().me.as_ref())
        .unwrap_or_else(|| WhatsAppIdentity { number: identity.workspace_id.clone(), lid: None });
    if let Some(history) = history {
        let folder = runtime.files_path(&history.connection_id);
        let archive = WhatsAppArchive::new(history, &folder, Arc::clone(&handle.session) as Arc<dyn MediaSource>);
        if handle.chats.attach(Arc::clone(&archive)) {
            runtime.spawn(archive.run(handle.child_token()));
        }
    }
    Ok(Arc::new(WhatsAppTransport::new(
        Arc::clone(runtime),
        handle,
        me,
        identity.workspace_id.clone(),
    )))
}

impl MessagingDriver for WhatsAppDriver {
    fn platform(&self) -> Platform {
        Platform::Whatsapp
    }

    fn required_credential(&self) -> &'static str {
        "whatsappStoreKey"
    }

    /// `LazyWhatsAppAdapter`: the connection opens on first use, while the service runs it (`is_current`).
    fn create_adapter(
        &self,
        credentials: &HashMap<String, String>,
        options: DriverOptions,
    ) -> Result<Arc<dyn MessagingAdapter>, AdapterError> {
        let adapter = WhatsAppAdapter::new(Arc::clone(&self.runtime), whatsapp_credentials(credentials));
        Ok(Arc::new(adapter.current_while(options.is_current)))
    }

    fn create_transport(
        &self,
        credentials: &HashMap<String, String>,
        identity: &ConnectionIdentity,
    ) -> Result<Arc<dyn MessagingTransport>, AdapterError> {
        let transport = create_transport(&self.runtime, &whatsapp_credentials(credentials), identity)?;
        Ok(transport as Arc<dyn MessagingTransport>)
    }
}
