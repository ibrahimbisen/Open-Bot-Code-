//! The calls the Telegram adapter makes. The relay (`TelegramGateway` in `messaging-types.ts`) holds the bot
//! token; the direct client in `bot_api.rs` holds it on this computer. The parameters are the JSON the
//! relay contract names (`TelegramCallParams`), so both take the same calls.
use crate::types::AdapterResult;
use async_trait::async_trait;
use serde_json::Value;
use std::path::Path;

/// `TelegramCallResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelegramCallResult {
    pub message_id: Option<i64>,
    pub bot_id: Option<String>,
    pub username: Option<String>,
    pub file_token: Option<String>,
    pub file_size: Option<u64>,
    pub upload_token: Option<String>,
}

pub const TELEGRAM_FILE_BYTES_LIMIT: u64 = 20 * 1024 * 1024;
pub const TELEGRAM_TEXT_LIMIT: usize = 32_000;

/// The methods the contract allows (`TELEGRAM_CALL_METHODS`).
pub const TELEGRAM_CALL_METHODS: [&str; 9] = [
    "getMe",
    "sendMessage",
    "editMessageText",
    "deleteMessage",
    "setMessageReaction",
    "answerCallbackQuery",
    "leaveChat",
    "getFile",
    "sendDocument",
];

#[async_trait]
pub trait TelegramGateway: Send + Sync {
    fn available(&self) -> bool;
    /// One Bot API call. `params` follow `TelegramCallParams` of the contract. A refused call is
    /// `AdapterError::Telegram` with the error code, the description and `retry_after`.
    async fn call(
        &self,
        bot_id: &str,
        method: &str,
        params: Value,
    ) -> AdapterResult<TelegramCallResult>;
    /// Writes the file behind a `getFile` ticket. Fails with `file_too_large` over the limit.
    async fn download(
        &self,
        file_token: &str,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()>;
    /// Sends the file for a `sendDocument` ticket. Returns the id of the new message.
    async fn upload(&self, upload_token: &str, path: &Path) -> AdapterResult<i64>;
}
