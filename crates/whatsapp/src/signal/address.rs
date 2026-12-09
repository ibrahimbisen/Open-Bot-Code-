//! Signal addresses of JIDs (`signal/address.ts`).
use super::SignalError;
use crate::binary::jid::jid_decode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalAddress {
    pub name: String,
    pub device_id: u32,
}

impl std::fmt::Display for SignalAddress {
    /// `addressToString`: `name.device`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.name, self.device_id)
    }
}

/// `jidToAddress`.
pub fn jid_to_address(jid: &str) -> Result<SignalAddress, SignalError> {
    let decoded = jid_decode(jid)
        .filter(|d| !d.user.is_empty())
        .ok_or_else(|| SignalError::invalid(format!("Invalid JID for a Signal address: {jid}")))?;
    let device_id = decoded.device_or_zero();
    if device_id == 99 && decoded.server != "hosted" && decoded.server != "hosted.lid" {
        return Err(SignalError::invalid(format!(
            "Device 99 is valid only on hosted servers: {jid}"
        )));
    }
    // `decoded.domainType ?? 0`: a NaN agent stays NaN in the TypeScript and prints as "NaN".
    let name = match decoded.domain_type {
        Some(0) => decoded.user,
        Some(domain) => format!("{}_{domain}", decoded.user),
        None => format!("{}_NaN", decoded.user),
    };
    Ok(SignalAddress { name, device_id })
}

pub fn jid_to_address_string(jid: &str) -> Result<String, SignalError> {
    Ok(jid_to_address(jid)?.to_string())
}

/// `senderKeyName`: `group::name::device`.
pub fn sender_key_name(group: &str, author: &SignalAddress) -> String {
    format!("{group}::{}::{}", author.name, author.device_id)
}
