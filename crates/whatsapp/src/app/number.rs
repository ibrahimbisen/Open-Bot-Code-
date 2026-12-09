//! Port of `whatsapp-number.ts`: WhatsApp credentials, the own identity, and JID and number helpers.
use std::collections::HashMap;

use codebot_messaging::js::utf16_len;

use crate::binary::jid::{is_jid_group, S_WHATSAPP_NET};
use crate::creds::Me;

/// `WHATSAPP_DIRECT_THREAD`.
pub const WHATSAPP_DIRECT_THREAD: &str = "dm";
/// `WHATSAPP_HISTORY_KEEP_MS` (90 days).
pub const WHATSAPP_HISTORY_KEEP_MS: i64 = 90 * 24 * 60 * 60_000;

/// `WhatsAppIdentity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsAppIdentity {
    pub number: String,
    pub lid: Option<String>,
}

/// `WhatsAppCredentials`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsAppCredentials {
    pub store_id: String,
    pub store_key: Vec<u8>,
    pub own_number: bool,
    pub working_message: bool,
    pub status_reactions: bool,
}

/// `whatsAppCredentials`.
pub fn whatsapp_credentials(values: &HashMap<String, String>) -> WhatsAppCredentials {
    let text = |key: &str| values.get(key).map(String::as_str);
    WhatsAppCredentials {
        store_id: text("storeId").unwrap_or("").to_string(),
        store_key: decode_base64_lenient(text("whatsappStoreKey").unwrap_or("")),
        own_number: text("ownNumber") != Some("0"),
        working_message: text("workingMessage") != Some("0"),
        status_reactions: text("statusReactions") != Some("0"),
    }
}

/// `whatsAppIdentity`, with `handle.store.creds.me` passed in as `me`.
pub fn whatsapp_identity(me: Option<&Me>) -> Option<WhatsAppIdentity> {
    let number = me
        .filter(|me| !me.id.is_empty())
        .map(|me| user_part(&me.id))
        .filter(|number| !number.is_empty())?;
    let lid = me
        .and_then(|me| me.lid.as_deref())
        .filter(|lid| !lid.is_empty())
        .map(|lid| format!("{}@lid", user_part(lid)));
    Some(WhatsAppIdentity { number, lid })
}

/// `maskedNumber`.
pub fn masked_number(number: &str) -> String {
    let len = utf16_len(number);
    if len <= 4 {
        return number.to_string();
    }
    format!("+{}{}", "\u{2022}".repeat(len - 4), last_utf16_units(number, 4))
}

/// `userJid`.
pub fn user_jid(number: &str) -> String {
    format!("{number}@{S_WHATSAPP_NET}")
}

/// `userPart` (never null in practice: `split` always yields a first element, so this returns a `String`).
pub fn user_part(jid: &str) -> String {
    let before_at = jid.split('@').next().unwrap_or("");
    before_at.split(':').next().unwrap_or("").to_string()
}

/// The `{ userId, threadKey }` pair that `whatsAppDirectChat` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsAppDirectChat {
    pub user_id: String,
    pub thread_key: String,
}

/// `whatsAppDirectChat`.
pub fn whatsapp_direct_chat(chat_jid: &str) -> Option<WhatsAppDirectChat> {
    if is_jid_group(chat_jid) {
        return None;
    }
    let user_id = user_part(chat_jid);
    (!user_id.is_empty()).then(|| WhatsAppDirectChat {
        user_id,
        thread_key: WHATSAPP_DIRECT_THREAD.to_string(),
    })
}

/// `whatsAppMention`.
pub fn whatsapp_mention(user_id: &str) -> String {
    if !user_id.is_empty() && user_id.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("@{user_id}")
    } else {
        user_id.to_string()
    }
}

/// `Buffer.from(text, "base64")`, lenient as Node is (URL-safe letters, other characters skipped, stop at `=`).
pub fn decode_base64_lenient(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out
}

/// The last `units` UTF-16 units of `text`. A surrogate pair that straddles the cut is dropped.
fn last_utf16_units(text: &str, units: usize) -> &str {
    let mut count = 0usize;
    let mut start = text.len();
    for (index, c) in text.char_indices().rev() {
        if count + c.len_utf16() > units {
            break;
        }
        count += c.len_utf16();
        start = index;
    }
    &text[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn history_keep_is_ninety_days() {
        assert_eq!(WHATSAPP_HISTORY_KEEP_MS, 7_776_000_000);
        assert_eq!(WHATSAPP_DIRECT_THREAD, "dm");
    }

    #[test]
    fn credentials_read_values_and_flags() {
        let c = whatsapp_credentials(&values(&[
            ("storeId", "abc"),
            ("whatsappStoreKey", "AQID"),
            ("ownNumber", "0"),
            ("statusReactions", "1"),
        ]));
        assert_eq!(c.store_id, "abc");
        assert_eq!(c.store_key, vec![1, 2, 3]);
        assert!(!c.own_number);
        assert!(c.working_message);
        assert!(c.status_reactions);
    }

    #[test]
    fn credentials_defaults_when_missing() {
        let c = whatsapp_credentials(&HashMap::new());
        assert_eq!(
            c,
            WhatsAppCredentials {
                store_id: String::new(),
                store_key: vec![],
                own_number: true,
                working_message: true,
                status_reactions: true,
            }
        );
    }

    #[test]
    fn flags_are_false_only_for_exact_zero() {
        let c = whatsapp_credentials(&values(&[("workingMessage", "yes"), ("statusReactions", "0")]));
        assert!(c.working_message);
        assert!(!c.status_reactions);
    }

    #[test]
    fn base64_is_lenient_like_node() {
        assert_eq!(decode_base64_lenient("AQID"), vec![1, 2, 3]);
        assert_eq!(decode_base64_lenient("AQI="), vec![1, 2]);
        assert_eq!(decode_base64_lenient("AQ"), vec![1]);
        assert_eq!(decode_base64_lenient("A"), Vec::<u8>::new());
        assert_eq!(decode_base64_lenient(""), Vec::<u8>::new());
        assert_eq!(decode_base64_lenient("AQ!ID"), vec![1, 2, 3]);
        assert_eq!(decode_base64_lenient("AQ=ID"), vec![1]);
        // URL-safe alphabet: '_' is 63 and '-' is 62, giving bytes FF and EF.
        assert_eq!(decode_base64_lenient("_-8"), vec![255, 239]);
    }

    #[test]
    fn identity_from_own_account() {
        let me = Me {
            id: "5511987654321:12@s.whatsapp.net".into(),
            name: None,
            lid: Some("123456:5@lid".into()),
            extra: Default::default(),
        };
        assert_eq!(
            whatsapp_identity(Some(&me)),
            Some(WhatsAppIdentity {
                number: "5511987654321".into(),
                lid: Some("123456@lid".into()),
            })
        );
    }

    #[test]
    fn identity_without_lid_or_account() {
        let me = Me {
            id: "5511987654321@s.whatsapp.net".into(),
            name: None,
            lid: None,
            extra: Default::default(),
        };
        assert_eq!(whatsapp_identity(Some(&me)).unwrap().lid, None);
        let empty_id = Me { id: String::new(), ..me.clone() };
        assert_eq!(whatsapp_identity(Some(&empty_id)), None);
        let at_only = Me { id: "@s.whatsapp.net".into(), ..me.clone() };
        assert_eq!(whatsapp_identity(Some(&at_only)), None);
        assert_eq!(whatsapp_identity(None), None);
    }

    #[test]
    fn masks_all_but_last_four() {
        assert_eq!(masked_number("5511987654321"), format!("+{}4321", "\u{2022}".repeat(9)));
        assert_eq!(masked_number("12345"), format!("+{}2345", "\u{2022}"));
        assert_eq!(masked_number("1234"), "1234");
        assert_eq!(masked_number("12"), "12");
        assert_eq!(masked_number(""), "");
    }

    #[test]
    fn user_jid_appends_pn_server() {
        assert_eq!(user_jid("5511"), "5511@s.whatsapp.net");
    }

    #[test]
    fn user_part_splits_at_at_and_colon() {
        assert_eq!(user_part("123:4@s.whatsapp.net"), "123");
        assert_eq!(user_part("999_1@lid"), "999_1");
        assert_eq!(user_part("abc"), "abc");
        assert_eq!(user_part(""), "");
        assert_eq!(user_part("@server"), "");
    }

    #[test]
    fn direct_chat_skips_groups_and_empty_users() {
        assert_eq!(
            whatsapp_direct_chat("5511987654321@s.whatsapp.net"),
            Some(WhatsAppDirectChat {
                user_id: "5511987654321".into(),
                thread_key: "dm".into(),
            })
        );
        assert_eq!(
            whatsapp_direct_chat("999:2@s.whatsapp.net").map(|c| c.user_id),
            Some("999".to_string())
        );
        assert_eq!(whatsapp_direct_chat("120@g.us"), None);
        assert_eq!(whatsapp_direct_chat("@s.whatsapp.net"), None);
    }

    #[test]
    fn mention_prefixes_only_digit_ids() {
        assert_eq!(whatsapp_mention("12345"), "@12345");
        assert_eq!(whatsapp_mention("12a"), "12a");
        assert_eq!(whatsapp_mention(""), "");
    }
}
