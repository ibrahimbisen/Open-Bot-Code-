//! The device credentials (`AuthenticationCreds` of Baileys) and their JSON form.
//!
//! The JSON is the one the TypeScript store writes (`JSON.stringify(creds, BufferJSON.replacer)`): byte fields
//! are `{"type":"Buffer","data":"<base64>"}`, and `account` (a protobuf object, which `JSON.stringify` turns
//! into its `toJSON` form) has base64 strings. Fields this port does not use are kept as they are, so a store
//! can go back and forth between the TypeScript and the Rust connector.
use crate::crypto::{KeyPair, SignedKeyPair, generate_key_pair, random_bytes, signed_key_pair};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Map, Value, json};

/// `BufferJSON.replacer` for bytes.
pub fn buffer_json(bytes: &[u8]) -> Value {
    json!({ "type": "Buffer", "data": B64.encode(bytes) })
}

/// `BufferJSON.reviver` for bytes: `{type: "Buffer", data: base64}`, or an object with only numeric keys and
/// number values (an old `Uint8Array` dump). A base64 string is also taken (protobuf `toJSON` form).
pub fn buffer_from_json(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("Buffer")
                && let Some(Value::String(data)) = map.get("data")
            {
                return B64.decode(data).ok();
            }
            if !map.is_empty() && map.keys().all(|k| k.parse::<i64>().is_ok()) {
                let mut entries: Vec<(i64, u8)> = Vec::with_capacity(map.len());
                for (k, v) in map {
                    entries.push((k.parse().ok()?, v.as_u64()? as u8));
                }
                // `Object.values` returns integer keys in ascending order.
                entries.sort_by_key(|(k, _)| *k);
                return Some(entries.into_iter().map(|(_, v)| v).collect());
            }
            None
        }
        Value::String(text) => B64.decode(text).ok(),
        _ => None,
    }
}

fn key_pair_json(pair: &KeyPair) -> Value {
    json!({ "private": buffer_json(&pair.private), "public": buffer_json(&pair.public) })
}

pub fn key_pair_from_json(value: &Value) -> Option<KeyPair> {
    let private: [u8; 32] = buffer_from_json(value.get("private")?)?.try_into().ok()?;
    let public = buffer_from_json(value.get("public")?)?;
    // A 33-byte public key with the type byte is taken too.
    let public: [u8; 32] = crate::crypto::strip_key_type(&public).ok()?;
    Some(KeyPair { public, private })
}

pub fn key_pair_to_json(pair: &KeyPair) -> Value {
    key_pair_json(pair)
}

/// `Contact` of the own account (`creds.me`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Me {
    pub id: String,
    pub name: Option<String>,
    pub lid: Option<String>,
    pub extra: Map<String, Value>,
}

/// `ADVSignedDeviceIdentity` as stored (bytes fields).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Account {
    pub details: Option<Vec<u8>>,
    pub account_signature_key: Option<Vec<u8>>,
    pub account_signature: Option<Vec<u8>>,
    pub device_signature: Option<Vec<u8>>,
}

impl Account {
    pub fn to_proto(&self) -> crate::proto::AdvSignedDeviceIdentity {
        crate::proto::AdvSignedDeviceIdentity {
            details: self.details.clone(),
            account_signature_key: self.account_signature_key.clone(),
            account_signature: self.account_signature.clone(),
            device_signature: self.device_signature.clone(),
        }
    }

    pub fn from_proto(value: &crate::proto::AdvSignedDeviceIdentity) -> Self {
        Account {
            details: value.details.clone(),
            account_signature_key: value.account_signature_key.clone(),
            account_signature: value.account_signature.clone(),
            device_signature: value.device_signature.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalIdentity {
    pub name: String,
    pub device_id: u32,
    pub identifier_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Creds {
    pub noise_key: KeyPair,
    pub pairing_ephemeral_key_pair: KeyPair,
    pub signed_identity_key: KeyPair,
    pub signed_pre_key: SignedKeyPair,
    pub registration_id: u32,
    pub adv_secret_key: String,
    pub me: Option<Me>,
    pub account: Option<Account>,
    pub signal_identities: Vec<SignalIdentity>,
    pub first_unuploaded_pre_key_id: u32,
    pub next_pre_key_id: u32,
    pub platform: Option<String>,
    pub routing_info: Option<Vec<u8>>,
    pub pairing_code: Option<String>,
    pub registered: bool,
    pub account_sync_counter: u64,
    /// Every other field (`processedHistoryMessages`, `accountSettings`, ...), kept unchanged.
    pub extra: Map<String, Value>,
}

/// `generateRegistrationId`: 14 random bits.
pub fn generate_registration_id() -> u32 {
    let bytes = random_bytes::<2>();
    // `Uint16Array.from(randomBytes(2))[0]` is the first byte only (one byte per element).
    (bytes[0] as u32) & 16383
}

impl Creds {
    /// `initAuthCreds`.
    pub fn new() -> Self {
        let identity = generate_key_pair();
        let signed_pre_key =
            signed_key_pair(&identity.private, 1).expect("fresh keys are valid");
        let mut extra = Map::new();
        extra.insert("processedHistoryMessages".into(), json!([]));
        extra.insert("accountSettings".into(), json!({ "unarchiveChats": false }));
        Creds {
            noise_key: generate_key_pair(),
            pairing_ephemeral_key_pair: generate_key_pair(),
            signed_identity_key: identity,
            signed_pre_key,
            registration_id: generate_registration_id(),
            adv_secret_key: B64.encode(random_bytes::<32>()),
            me: None,
            account: None,
            signal_identities: Vec::new(),
            first_unuploaded_pre_key_id: 1,
            next_pre_key_id: 1,
            platform: None,
            routing_info: None,
            pairing_code: None,
            registered: false,
            account_sync_counter: 0,
            extra,
        }
    }

    pub fn linked(&self) -> bool {
        self.me.as_ref().is_some_and(|me| !me.id.is_empty())
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("noiseKey".into(), key_pair_json(&self.noise_key));
        map.insert(
            "pairingEphemeralKeyPair".into(),
            key_pair_json(&self.pairing_ephemeral_key_pair),
        );
        map.insert("signedIdentityKey".into(), key_pair_json(&self.signed_identity_key));
        map.insert(
            "signedPreKey".into(),
            json!({
                "keyPair": key_pair_json(&self.signed_pre_key.key_pair),
                "signature": buffer_json(&self.signed_pre_key.signature),
                "keyId": self.signed_pre_key.key_id,
            }),
        );
        map.insert("registrationId".into(), json!(self.registration_id));
        map.insert("advSecretKey".into(), json!(self.adv_secret_key));
        map.insert("nextPreKeyId".into(), json!(self.next_pre_key_id));
        map.insert(
            "firstUnuploadedPreKeyId".into(),
            json!(self.first_unuploaded_pre_key_id),
        );
        map.insert("accountSyncCounter".into(), json!(self.account_sync_counter));
        map.insert("registered".into(), json!(self.registered));
        if let Some(me) = &self.me {
            let mut value = me.extra.clone();
            value.insert("id".into(), json!(me.id));
            if let Some(name) = &me.name {
                value.insert("name".into(), json!(name));
            }
            if let Some(lid) = &me.lid {
                value.insert("lid".into(), json!(lid));
            }
            map.insert("me".into(), Value::Object(value));
        }
        if let Some(account) = &self.account {
            // The protobuf `toJSON` form: base64 strings, absent fields left out.
            let mut value = Map::new();
            for (name, field) in [
                ("details", &account.details),
                ("accountSignatureKey", &account.account_signature_key),
                ("accountSignature", &account.account_signature),
                ("deviceSignature", &account.device_signature),
            ] {
                if let Some(bytes) = field {
                    value.insert(name.into(), json!(B64.encode(bytes)));
                }
            }
            map.insert("account".into(), Value::Object(value));
        }
        if !self.signal_identities.is_empty() {
            map.insert(
                "signalIdentities".into(),
                Value::Array(
                    self.signal_identities
                        .iter()
                        .map(|identity| {
                            json!({
                                "identifier": { "name": identity.name, "deviceId": identity.device_id },
                                "identifierKey": buffer_json(&identity.identifier_key),
                            })
                        })
                        .collect(),
                ),
            );
        }
        if let Some(platform) = &self.platform {
            map.insert("platform".into(), json!(platform));
        }
        if let Some(routing) = &self.routing_info {
            map.insert("routingInfo".into(), buffer_json(routing));
        }
        if let Some(code) = &self.pairing_code {
            map.insert("pairingCode".into(), json!(code));
        }
        for (key, value) in &self.extra {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
        Value::Object(map)
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let signed = map.get("signedPreKey")?;
        let me = map.get("me").and_then(Value::as_object).and_then(|me| {
            let id = me.get("id")?.as_str()?.to_string();
            let mut extra = me.clone();
            extra.remove("id");
            let name = extra
                .remove("name")
                .and_then(|v| v.as_str().map(str::to_string));
            let lid = extra
                .remove("lid")
                .and_then(|v| v.as_str().map(str::to_string));
            Some(Me {
                id,
                name,
                lid,
                extra,
            })
        });
        let account = map.get("account").and_then(Value::as_object).map(|account| Account {
            details: account.get("details").and_then(buffer_from_json),
            account_signature_key: account.get("accountSignatureKey").and_then(buffer_from_json),
            account_signature: account.get("accountSignature").and_then(buffer_from_json),
            device_signature: account.get("deviceSignature").and_then(buffer_from_json),
        });
        let signal_identities = map
            .get("signalIdentities")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|item| {
                        Some(SignalIdentity {
                            name: item.get("identifier")?.get("name")?.as_str()?.to_string(),
                            device_id: item
                                .get("identifier")?
                                .get("deviceId")
                                .and_then(Value::as_u64)
                                .unwrap_or(0) as u32,
                            identifier_key: buffer_from_json(item.get("identifierKey")?)?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let known = [
            "noiseKey",
            "pairingEphemeralKeyPair",
            "signedIdentityKey",
            "signedPreKey",
            "registrationId",
            "advSecretKey",
            "me",
            "account",
            "signalIdentities",
            "nextPreKeyId",
            "firstUnuploadedPreKeyId",
            "platform",
            "routingInfo",
            "pairingCode",
            "registered",
            "accountSyncCounter",
        ];
        let extra: Map<String, Value> = map
            .iter()
            .filter(|(k, _)| !known.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Some(Creds {
            noise_key: key_pair_from_json(map.get("noiseKey")?)?,
            pairing_ephemeral_key_pair: key_pair_from_json(map.get("pairingEphemeralKeyPair")?)?,
            signed_identity_key: key_pair_from_json(map.get("signedIdentityKey")?)?,
            signed_pre_key: SignedKeyPair {
                key_pair: key_pair_from_json(signed.get("keyPair")?)?,
                signature: buffer_from_json(signed.get("signature")?)?,
                key_id: signed.get("keyId")?.as_u64()? as u32,
            },
            registration_id: map.get("registrationId")?.as_u64()? as u32,
            adv_secret_key: map.get("advSecretKey")?.as_str()?.to_string(),
            me,
            account,
            signal_identities,
            first_unuploaded_pre_key_id: map
                .get("firstUnuploadedPreKeyId")
                .and_then(Value::as_u64)
                .unwrap_or(1) as u32,
            next_pre_key_id: map.get("nextPreKeyId").and_then(Value::as_u64).unwrap_or(1) as u32,
            platform: map.get("platform").and_then(Value::as_str).map(str::to_string),
            routing_info: map.get("routingInfo").and_then(buffer_from_json),
            pairing_code: map.get("pairingCode").and_then(Value::as_str).map(str::to_string),
            registered: map.get("registered").and_then(Value::as_bool).unwrap_or(false),
            account_sync_counter: map
                .get("accountSyncCounter")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            extra,
        })
    }
}

impl Default for Creds {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_json() {
        let mut creds = Creds::new();
        creds.me = Some(Me {
            id: "15550001111:3@s.whatsapp.net".into(),
            name: Some("Test".into()),
            lid: Some("999:3@lid".into()),
            extra: Map::new(),
        });
        creds.account = Some(Account {
            details: Some(vec![1, 2, 3]),
            account_signature_key: Some(vec![4; 32]),
            account_signature: Some(vec![5; 64]),
            device_signature: Some(vec![6; 64]),
        });
        creds.routing_info = Some(vec![9, 9]);
        let json = creds.to_json();
        let back = Creds::from_json(&json).unwrap();
        assert_eq!(back, creds);
        assert_eq!(json["noiseKey"]["public"]["type"], "Buffer");
        assert_eq!(json["account"]["details"], "AQID");
    }

    #[test]
    fn reads_numeric_key_buffers() {
        let value = json!({"0": 1, "1": 2, "10": 3, "2": 4});
        assert_eq!(buffer_from_json(&value), Some(vec![1, 2, 4, 3]));
    }
}
