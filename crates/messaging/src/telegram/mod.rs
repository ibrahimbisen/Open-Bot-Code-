//! Telegram (`src/backend/messaging/telegram/`).
pub mod adapter;
pub mod bot_api;
pub mod chats;
pub mod gateway;
pub mod render;
pub mod transport;
pub mod updates;

use crate::history::MessagingHistoryStore;
use crate::ingress::Ingress;
use crate::types::{
    AdapterError, ConnectionIdentity, DriverOptions, MessagingAdapter, MessagingDriver,
    MessagingTransport, Platform,
};
use std::collections::HashMap;
use std::sync::Arc;

/// `telegramDriver`: credentials are `botId`, `chatId` and, when known, `botUsername` and `chatTitle`.
pub struct TelegramDriver {
    ingress: Option<Arc<dyn Ingress>>,
    history: Option<Arc<dyn MessagingHistoryStore>>,
    chats: chats::TelegramChats,
}

impl TelegramDriver {
    pub fn new(
        ingress: Option<Arc<dyn Ingress>>,
        history: Option<Arc<dyn MessagingHistoryStore>>,
    ) -> Self {
        Self {
            ingress,
            history,
            chats: chats::TelegramChats::default(),
        }
    }

    fn chat(
        &self,
        credentials: &HashMap<String, String>,
    ) -> (String, String, Arc<chats::TelegramChatState>) {
        let value = |key: &str| credentials.get(key).cloned().unwrap_or_default();
        let (bot_id, chat_id) = (value("botId"), value("chatId"));
        let state = self.chats.get(
            &bot_id,
            &chat_id,
            &value("chatTitle"),
            &value("botUsername"),
        );
        (bot_id, chat_id, state)
    }

    fn require_ingress(&self) -> Result<Arc<dyn Ingress>, AdapterError> {
        self.ingress
            .clone()
            .ok_or_else(|| AdapterError::other("Telegram is not supported on this computer."))
    }
}

impl MessagingDriver for TelegramDriver {
    fn platform(&self) -> Platform {
        Platform::Telegram
    }

    fn required_credential(&self) -> &'static str {
        "botId"
    }

    fn create_adapter(
        &self,
        credentials: &HashMap<String, String>,
        options: DriverOptions,
    ) -> Result<Arc<dyn MessagingAdapter>, AdapterError> {
        let ingress = self.require_ingress()?;
        let (bot_id, chat_id, state) = self.chat(credentials);
        if let Some(history) = &self.history {
            state.attach(chats::TelegramArchive {
                connection_id: options.connection_id.clone(),
                chat_id: chat_id.clone(),
                store: Arc::clone(history),
            });
        }
        Ok(Arc::new(adapter::TelegramAdapter::new(
            ingress,
            &bot_id,
            &chat_id,
            state,
            options.rate_limited,
        )))
    }

    fn create_transport(
        &self,
        credentials: &HashMap<String, String>,
        identity: &ConnectionIdentity,
    ) -> Result<Arc<dyn MessagingTransport>, AdapterError> {
        let ingress = self.require_ingress()?;
        let (_, chat_id, state) = self.chat(credentials);
        Ok(Arc::new(transport::TelegramTransport::new(
            identity.clone(),
            ingress,
            state,
            &chat_id,
        )))
    }
}
