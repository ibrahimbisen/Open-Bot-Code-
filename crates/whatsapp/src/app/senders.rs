//! Port of `whatsapp-senders.ts`: who may talk to a WhatsApp connection, and the pairing requests of unknown
//! senders.
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use codebot_messaging::js::{iso_from_ms, parse_iso_ms, prefix_utf16};

use crate::crypto::random_bytes;

/// `PAIRING_REQUEST_TTL_MS`.
const PAIRING_REQUEST_TTL_MS: i64 = 60 * 60 * 1000;
/// `CODE_ALPHABET` (32 characters: no I, O, 0 or 1).
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// `MESSAGING_LIMITS.pendingRequests`.
const PENDING_REQUESTS_LIMIT: usize = 3;
/// `MESSAGING_LIMITS.name` (UTF-16 units).
const NAME_LIMIT: usize = 256;

/// `WhatsAppSenderRules`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SenderRules {
    pub own_number: bool,
    /// Allowed contact numbers, as keys, with their saved names (in the order of the store, as the `Map`).
    pub contacts: IndexMap<String, String>,
    /// Allowed group JIDs (in the order of the store, as the `Set`).
    pub groups: IndexSet<String>,
    /// Chat JIDs and numbers that may be read but not answered.
    pub read_only: HashSet<String>,
}

/// `SenderDecision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderDecision {
    Allow,
    Pair,
    Save,
    Ignore,
}

/// `SenderFacts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderFacts {
    pub is_group: bool,
    pub chat_jid: String,
    pub author_number: Option<String>,
    pub contact_number: Option<String>,
    pub is_self_chat: bool,
    pub from_me: bool,
}

/// `senderDecision`.
pub fn sender_decision(rules: &SenderRules, facts: &SenderFacts) -> SenderDecision {
    if facts.is_self_chat {
        return SenderDecision::Allow;
    }
    let allowed_group = facts.is_group && rules.groups.contains(&facts.chat_jid);
    let allowed_contact = !facts.is_group
        && facts
            .contact_number
            .as_deref()
            .is_some_and(|number| allows_contact(rules, number));
    if facts.from_me {
        return if allowed_group || allowed_contact {
            SenderDecision::Save
        } else {
            SenderDecision::Ignore
        };
    }
    if facts.is_group {
        if !allowed_group {
            return SenderDecision::Ignore;
        }
        return if rules.read_only.contains(&facts.chat_jid) {
            SenderDecision::Save
        } else {
            SenderDecision::Allow
        };
    }
    if let Some(author) = facts.author_number.as_deref().filter(|author| !author.is_empty())
        && allows_contact(rules, author)
    {
        return if read_only_contact(rules, author) {
            SenderDecision::Save
        } else {
            SenderDecision::Allow
        };
    }
    let has_author = facts.author_number.as_deref().is_some_and(|author| !author.is_empty());
    if rules.own_number || !has_author {
        return SenderDecision::Ignore;
    }
    SenderDecision::Pair
}

/// `isReadOnlyChat`.
pub fn is_read_only_chat(rules: &SenderRules, chat_jid: &str) -> bool {
    let mut parts = chat_jid.split('@');
    let user = parts.next().unwrap_or("");
    let domain = parts.next();
    if domain == Some("g.us") {
        return rules.read_only.contains(chat_jid);
    }
    read_only_contact(rules, user.split(':').next().unwrap_or(""))
}

/// `readOnlyContact` (private in the TypeScript).
fn read_only_contact(rules: &SenderRules, number: &str) -> bool {
    whatsapp_number_forms(number)
        .iter()
        .any(|form| rules.read_only.contains(form))
}

/// `whatsAppNumberForms`.
pub fn whatsapp_number_forms(number: &str) -> Vec<String> {
    match brazil_parts(number) {
        None => vec![number.to_string()],
        Some((area, nine, local)) => {
            let other = if nine {
                format!("55{area}{local}")
            } else {
                format!("55{area}9{local}")
            };
            vec![number.to_string(), other]
        }
    }
}

/// The parts of `/^55([1-9]{2})(9?)([6-9][0-9]{7})$/u`: area code, whether the `9` is present, and the local
/// number.
fn brazil_parts(number: &str) -> Option<(&str, bool, &str)> {
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let rest = number.strip_prefix("55")?;
    let (area, after_area) = (rest.get(..2)?, rest.get(2..)?);
    if !area.bytes().all(|byte| (b'1'..=b'9').contains(&byte)) {
        return None;
    }
    // Eight local digits, with an optional `9` in front of them.
    let (nine, local) = match after_area.len() {
        8 => (false, after_area),
        9 if after_area.starts_with('9') => (true, &after_area[1..]),
        _ => return None,
    };
    if matches!(local.bytes().next(), Some(b'6'..=b'9')) {
        Some((area, nine, local))
    } else {
        None
    }
}

/// `allowsContact`.
pub fn allows_contact(rules: &SenderRules, number: &str) -> bool {
    whatsapp_number_forms(number)
        .iter()
        .any(|form| rules.contacts.contains_key(form))
}

/// `WhatsAppPairingRequest`: the contract type. `expires_at` is an ISO time string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRequest {
    pub code: String,
    pub sender_id: String,
    pub name: String,
    pub expires_at: String,
}

/// The `{ code, created }` result of `WhatsAppPairingRequests.request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRequested {
    pub code: String,
    pub created: bool,
}

/// `WhatsAppPairingRequests`. The clock is passed to each method as `now_ms`.
#[derive(Debug, Default)]
pub struct PairingRequests {
    requests: HashMap<String, Vec<PairingRequest>>,
}

impl PairingRequests {
    /// `new WhatsAppPairingRequests()`.
    pub fn new() -> Self {
        Self::default()
    }

    /// `WhatsAppPairingRequests.list`.
    pub fn list(&mut self, workspace_id: &str, now_ms: i64) -> Vec<PairingRequest> {
        self.prune(workspace_id, now_ms)
    }

    /// `WhatsAppPairingRequests.request`. `None` when the workspace already has the most pending requests.
    pub fn request(
        &mut self,
        workspace_id: &str,
        sender_id: &str,
        name: &str,
        now_ms: i64,
    ) -> Option<PairingRequested> {
        let mut live = self.prune(workspace_id, now_ms);
        if let Some(existing) = live.iter().find(|request| request.sender_id == sender_id) {
            return Some(PairingRequested {
                code: existing.code.clone(),
                created: false,
            });
        }
        if live.len() >= PENDING_REQUESTS_LIMIT {
            return None;
        }
        let prefix = prefix_utf16(name, NAME_LIMIT);
        let request = PairingRequest {
            code: new_code(),
            sender_id: sender_id.to_string(),
            name: if prefix.is_empty() { sender_id.to_string() } else { prefix },
            expires_at: iso_from_ms(now_ms + PAIRING_REQUEST_TTL_MS),
        };
        let code = request.code.clone();
        live.push(request);
        self.requests.insert(workspace_id.to_string(), live);
        Some(PairingRequested { code, created: true })
    }

    /// `WhatsAppPairingRequests.take`: removes and returns the live request with this code.
    pub fn take(&mut self, workspace_id: &str, code: &str, now_ms: i64) -> Option<PairingRequest> {
        let mut live = self.prune(workspace_id, now_ms);
        let position = live.iter().position(|request| request.code == code)?;
        let found = live.remove(position);
        self.requests.insert(workspace_id.to_string(), live);
        Some(found)
    }

    /// `WhatsAppPairingRequests.clear`.
    pub fn clear(&mut self, workspace_id: &str) {
        self.requests.remove(workspace_id);
    }

    /// Keeps the requests whose `Date.parse(expiresAt)` is after `now_ms` and stores that list. An unparsable
    /// time (NaN in JavaScript) never compares greater, so such a request is dropped.
    fn prune(&mut self, workspace_id: &str, now_ms: i64) -> Vec<PairingRequest> {
        let mut live = self.requests.remove(workspace_id).unwrap_or_default();
        live.retain(|request| parse_iso_ms(&request.expires_at).is_some_and(|expires| expires > now_ms));
        self.requests.insert(workspace_id.to_string(), live.clone());
        live
    }
}

/// `newCode`: six characters from `CODE_ALPHABET`. 256 is a multiple of 32, so the choice is uniform.
fn new_code() -> String {
    random_bytes::<6>()
        .iter()
        .map(|byte| char::from(CODE_ALPHABET[usize::from(*byte) % CODE_ALPHABET.len()]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> SenderRules {
        SenderRules {
            own_number: false,
            contacts: IndexMap::from([
                ("5511987654321".to_string(), "Ana".to_string()),
                ("5511961234567".to_string(), "Bia".to_string()),
            ]),
            groups: IndexSet::from(["120@g.us".to_string(), "130@g.us".to_string()]),
            read_only: HashSet::from(["120@g.us".to_string(), "5511961234567".to_string()]),
        }
    }

    fn dm(author: Option<&str>, contact: Option<&str>, from_me: bool) -> SenderFacts {
        SenderFacts {
            is_group: false,
            chat_jid: "5511987654321@s.whatsapp.net".into(),
            author_number: author.map(Into::into),
            contact_number: contact.map(Into::into),
            is_self_chat: false,
            from_me,
        }
    }

    fn group(chat: &str, from_me: bool) -> SenderFacts {
        SenderFacts {
            is_group: true,
            chat_jid: chat.into(),
            author_number: Some("5511987654321".into()),
            contact_number: None,
            is_self_chat: false,
            from_me,
        }
    }

    #[test]
    fn self_chat_is_always_allowed() {
        let mut rules = rules();
        rules.own_number = true;
        let facts = SenderFacts {
            is_self_chat: true,
            ..dm(Some("5511555555555"), None, false)
        };
        assert_eq!(sender_decision(&rules, &facts), SenderDecision::Allow);
    }

    #[test]
    fn group_decisions() {
        let rules = rules();
        assert_eq!(sender_decision(&rules, &group("130@g.us", false)), SenderDecision::Allow);
        assert_eq!(sender_decision(&rules, &group("120@g.us", false)), SenderDecision::Save);
        assert_eq!(sender_decision(&rules, &group("999@g.us", false)), SenderDecision::Ignore);
        assert_eq!(sender_decision(&rules, &group("130@g.us", true)), SenderDecision::Save);
        assert_eq!(sender_decision(&rules, &group("999@g.us", true)), SenderDecision::Ignore);
    }

    #[test]
    fn own_messages_in_a_direct_chat_are_saved_only_for_known_contacts() {
        let rules = rules();
        assert_eq!(
            sender_decision(&rules, &dm(None, Some("551187654321"), true)),
            SenderDecision::Save
        );
        assert_eq!(
            sender_decision(&rules, &dm(None, Some("5511555555555"), true)),
            SenderDecision::Ignore
        );
    }

    #[test]
    fn direct_messages_from_contacts() {
        let rules = rules();
        assert_eq!(
            sender_decision(&rules, &dm(Some("5511987654321"), None, false)),
            SenderDecision::Allow
        );
        assert_eq!(
            sender_decision(&rules, &dm(Some("551187654321"), None, false)),
            SenderDecision::Allow
        );
        assert_eq!(
            sender_decision(&rules, &dm(Some("5511961234567"), None, false)),
            SenderDecision::Save
        );
    }

    #[test]
    fn direct_messages_from_strangers() {
        let mut rules = rules();
        assert_eq!(
            sender_decision(&rules, &dm(Some("5511555555555"), None, false)),
            SenderDecision::Pair
        );
        rules.own_number = true;
        assert_eq!(
            sender_decision(&rules, &dm(Some("5511555555555"), None, false)),
            SenderDecision::Ignore
        );
        rules.own_number = false;
        assert_eq!(sender_decision(&rules, &dm(None, None, false)), SenderDecision::Ignore);
        assert_eq!(sender_decision(&rules, &dm(Some(""), None, false)), SenderDecision::Ignore);
    }

    #[test]
    fn read_only_chats() {
        let mut rules = rules();
        rules.read_only.insert("a@b@g.us".to_string());
        rules.read_only.insert("a".to_string());
        assert!(is_read_only_chat(&rules, "120@g.us"));
        assert!(!is_read_only_chat(&rules, "130@g.us"));
        assert!(is_read_only_chat(&rules, "5511961234567@s.whatsapp.net"));
        assert!(is_read_only_chat(&rules, "5511961234567:7@s.whatsapp.net"));
        // The domain is the second part of the split, so "a@b@g.us" is a contact chat for "a".
        assert!(is_read_only_chat(&rules, "a@b@g.us"));
        assert!(!is_read_only_chat(&rules, "5511987654321@s.whatsapp.net"));
        // The other form of a read-only Brazilian number counts too.
        assert!(is_read_only_chat(&rules, "551161234567@s.whatsapp.net"));
    }

    #[test]
    fn brazilian_numbers_have_two_forms() {
        assert_eq!(
            whatsapp_number_forms("5511987654321"),
            vec!["5511987654321".to_string(), "551187654321".to_string()]
        );
        assert_eq!(
            whatsapp_number_forms("551187654321"),
            vec!["551187654321".to_string(), "5511987654321".to_string()]
        );
    }

    #[test]
    fn other_numbers_have_one_form() {
        assert_eq!(whatsapp_number_forms("5511512345678"), vec!["5511512345678".to_string()]);
        assert_eq!(whatsapp_number_forms("55119876543"), vec!["55119876543".to_string()]);
        assert_eq!(whatsapp_number_forms("15551234567"), vec!["15551234567".to_string()]);
        assert_eq!(whatsapp_number_forms("5501987654321"), vec!["5501987654321".to_string()]);
        assert_eq!(whatsapp_number_forms("5511987654321x"), vec!["5511987654321x".to_string()]);
    }

    #[test]
    fn allows_contact_checks_both_forms() {
        let rules = rules();
        assert!(allows_contact(&rules, "551187654321"));
        assert!(allows_contact(&rules, "5511987654321"));
        assert!(!allows_contact(&rules, "5511555555555"));
    }

    fn at(iso: &str) -> i64 {
        parse_iso_ms(iso).expect("valid test time")
    }

    #[test]
    fn request_creates_then_reuses_the_code_for_a_sender() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        let first = requests.request("ws", "5511555555555", "Carla", now).expect("room");
        assert!(first.created);
        assert_eq!(first.code.len(), 6);
        assert!(first.code.bytes().all(|b| CODE_ALPHABET.contains(&b)));
        let again = requests.request("ws", "5511555555555", "Carla", now).expect("room");
        assert_eq!(again, PairingRequested { code: first.code.clone(), created: false });
    }

    #[test]
    fn request_stores_name_and_expiry() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        requests.request("ws", "5511555555555", "", now).expect("room");
        requests.request("ws", "5511666666666", &"x".repeat(300), now).expect("room");
        let live = requests.list("ws", now);
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].name, "5511555555555");
        assert_eq!(live[1].name, "x".repeat(256));
        assert_eq!(live[0].expires_at, "2026-12-09T11:00:00.000Z");
    }

    #[test]
    fn at_most_three_pending_requests_per_workspace() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        for sender in ["1", "2", "3"] {
            assert!(requests.request("ws", sender, "n", now).is_some());
        }
        assert_eq!(requests.request("ws", "4", "n", now), None);
        // Another workspace has its own room.
        assert!(requests.request("other", "4", "n", now).is_some());
    }

    #[test]
    fn requests_expire_after_an_hour() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        requests.request("ws", "1", "n", now).expect("room");
        assert_eq!(requests.list("ws", now + PAIRING_REQUEST_TTL_MS - 1).len(), 1);
        assert_eq!(requests.list("ws", now + PAIRING_REQUEST_TTL_MS).len(), 0);
    }

    #[test]
    fn take_removes_a_live_request() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        let code = requests.request("ws", "1", "n", now).expect("room").code;
        assert_eq!(requests.take("ws", "!!!!!!", now), None);
        let taken = requests.take("ws", &code, now).expect("live");
        assert_eq!(taken.sender_id, "1");
        assert_eq!(requests.take("ws", &code, now), None);
        assert!(requests.list("ws", now).is_empty());
    }

    #[test]
    fn expired_requests_cannot_be_taken() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        let code = requests.request("ws", "1", "n", now).expect("room").code;
        assert_eq!(requests.take("ws", &code, now + PAIRING_REQUEST_TTL_MS), None);
    }

    #[test]
    fn clear_forgets_the_workspace() {
        let mut requests = PairingRequests::new();
        let now = at("2026-12-09T10:00:00.000Z");
        requests.request("ws", "1", "n", now).expect("room");
        requests.clear("ws");
        assert!(requests.list("ws", now).is_empty());
    }

    #[test]
    fn alphabet_has_thirty_two_characters_without_ambiguous_ones() {
        assert_eq!(CODE_ALPHABET.len(), 32);
        assert!(!CODE_ALPHABET.contains(&b'I'));
        assert!(!CODE_ALPHABET.contains(&b'O'));
        assert!(!CODE_ALPHABET.contains(&b'0'));
        assert!(!CODE_ALPHABET.contains(&b'1'));
    }
}
