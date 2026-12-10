//! The bookkeeping of the shown notifications (`desktop-notifications.ts`: the retained set; `renderer-forwarders.ts`:
//! `requestNotifications`, `chatNotifications`, `channelNotifications`). A notification is a number the app gave
//! when it showed it (`Ports::show`); this keeps which ones to close and when, never more than
//! [`RETAINED_NOTIFICATION_LIMIT`] of each set (the oldest is forgotten, not closed).
use super::content::settled_request_keys;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// `RETAINED_NOTIFICATION_LIMIT`.
pub const RETAINED_NOTIFICATION_LIMIT: usize = 50;

/// `chatKey(serverId, chat)`.
pub fn chat_key(server_id: &str, agent_id: Option<&str>, channel_id: Option<&str>) -> String {
    match (channel_id, agent_id) {
        (Some(channel), _) => format!("{server_id}\nchannel:{channel}"),
        (None, agent) => format!("{server_id}\nagent:{}", agent.unwrap_or_default()),
    }
}

#[derive(Default)]
pub struct Retained {
    /// `requestNotifications`: the key, and the notification (`None` while its content is being made), oldest first.
    requests: Vec<(String, Option<u64>)>,
    /// `chatNotifications`.
    chats: HashMap<String, VecDeque<u64>>,
    /// `channelNotifications` (a channel's newest reply).
    channels: HashMap<String, u64>,
    /// `retained` of `desktop-notifications.ts`.
    retained: VecDeque<u64>,
}

impl Retained {
    /// `showRetainedNotification`: keeps the notification; forgets the oldest beyond the limit.
    pub fn retain(&mut self, id: u64) {
        self.retained.push_back(id);
        while self.retained.len() > RETAINED_NOTIFICATION_LIMIT {
            self.retained.pop_front();
        }
    }

    pub fn retained_count(&self) -> usize {
        self.retained.len()
    }

    /// `closeRetainedNotification` / release: forgets it.
    fn forget(&mut self, id: u64) {
        self.retained.retain(|kept| *kept != id);
    }

    /// `if (!requestNotifications.has(key)) requestNotifications.set(key, null)`.
    pub fn begin_request(&mut self, key: &str) {
        if !self.has_request(key) {
            self.requests.push((key.to_owned(), None));
        }
    }

    pub fn has_request(&self, key: &str) -> bool {
        self.requests.iter().any(|(kept, _)| kept == key)
    }

    /// `finally { if (requestNotifications.get(key) === null) requestNotifications.delete(key) }`.
    pub fn finish_request(&mut self, key: &str) {
        self.requests.retain(|(kept, shown)| kept != key || shown.is_some());
    }

    /// The notification is shown: the previous one of the key is to be closed (returned); the oldest keys beyond the
    /// limit are forgotten.
    pub fn attach_request(&mut self, key: &str, id: u64) -> Option<u64> {
        let mut previous = None;
        if let Some(slot) = self.requests.iter_mut().find(|(kept, _)| kept == key) {
            previous = slot.1.replace(id);
        } else {
            self.requests.push((key.to_owned(), Some(id)));
        }
        while self.requests.len() > RETAINED_NOTIFICATION_LIMIT {
            self.requests.remove(0);
        }
        if let Some(previous) = previous {
            self.forget(previous);
        }
        self.retain(id);
        previous
    }

    /// `withdrawRequestNotification(key)`: the notification to close, if one is shown.
    pub fn withdraw_request(&mut self, key: &str) -> Option<u64> {
        let at = self.requests.iter().position(|(kept, _)| kept == key)?;
        let id = self.requests.remove(at).1?;
        self.forget(id);
        Some(id)
    }

    /// `withdrawSettledNotifications(serverId, snapshot)`: the notifications of the requests that are no longer pending.
    pub fn withdraw_settled(&mut self, server_id: &str, snapshot: &Value) -> Vec<u64> {
        let shown: Vec<String> = self.requests.iter().map(|(key, _)| key.clone()).collect();
        let settled = settled_request_keys(server_id, snapshot, shown.iter().map(String::as_str));
        settled.iter().filter_map(|key| self.withdraw_request(key)).collect()
    }

    /// `trackChatNotification`.
    pub fn track_chat(&mut self, key: &str, id: u64) {
        let shown = self.chats.entry(key.to_owned()).or_default();
        shown.push_back(id);
        while shown.len() > RETAINED_NOTIFICATION_LIMIT {
            shown.pop_front();
        }
    }

    /// `closeChatNotifications` (when the app has the focus): the notifications of the chat to close.
    pub fn close_chat(&mut self, key: &str, app_focused: bool) -> Vec<u64> {
        if !app_focused {
            return Vec::new();
        }
        let shown: Vec<u64> = self.chats.remove(key).map(Vec::from).unwrap_or_default().into_iter().collect();
        for id in &shown {
            self.forget(*id);
        }
        shown
    }

    /// A channel's newest reply is shown: the one it replaces is to be closed.
    pub fn replace_channel(&mut self, key: &str, id: u64) -> Option<u64> {
        let previous = self.channels.insert(key.to_owned(), id);
        if let Some(previous) = previous {
            self.forget(previous);
        }
        self.retain(id);
        previous
    }

    /// The notification is gone (clicked, closed, failed): `release`.
    pub fn release(&mut self, id: u64) {
        self.forget(id);
        self.requests.retain(|(_, shown)| *shown != Some(id));
        self.channels.retain(|_, shown| *shown != id);
        for shown in self.chats.values_mut() {
            shown.retain(|kept| *kept != id);
        }
        self.chats.retain(|_, shown| !shown.is_empty());
    }
}
