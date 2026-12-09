//! The Signal repository over the device store: the Rust side of `packages/whatsapp/src/signal-repository.ts`
//! and of the LID mapping store (`Signal/lid-mapping.ts` of Baileys).
//!
//! Key rows keep the TypeScript forms, so a store moves between the two connectors: `session`,
//! `sender-key` and `identity-key` are BufferJSON bytes, `pre-key` is a BufferJSON key pair, `lid-mapping`
//! holds `pnUser -> lidUser` and `lidUser_reverse -> pnUser` strings, and `device-list` an array of device
//! numbers as strings. Each call takes one lock, so a read-modify-write of a record is never interleaved
//! (the TypeScript used `keys.transaction` per address for the same reason).
use crate::binary::jid::{
    is_hosted_lid_user, is_hosted_pn_user, is_lid_user, is_pn_user, jid_decode, jid_encode,
    jid_normalized_user, DOMAIN_HOSTED_LID,
};
use crate::creds::{buffer_from_json, buffer_json, key_pair_from_json, key_pair_to_json};
use crate::crypto::{generate_key_pair, with_key_type, KeyPair};
use crate::signal::address::{jid_to_address, jid_to_address_string, sender_key_name};
use crate::signal::group_cipher::{
    create_distribution_message, create_own_sender_key, decrypt_group_message,
    encrypt_group_message, is_own_sender_key, process_distribution_message,
};
use crate::signal::messages::decode_pre_key_signal_message;
use crate::signal::sender_key_record::SenderKeyRecord;
use crate::signal::session_builder::{initiate_session, respond_session, PreKeyBundle};
use crate::signal::session_cipher::{
    decrypt_pre_key_signal_message, decrypt_signal_message, encrypt_message, EncryptedMessage,
    LocalParty,
};
use crate::signal::session_record::SessionRecord;
use crate::signal::SignalError;
use crate::store::{DeviceStore, KeyWrite, StoreError};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Debug, thiserror::Error)]
pub enum RepoError {
    #[error(transparent)]
    Signal(#[from] SignalError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{0}")]
    Other(String),
}

pub type RepoResult<T> = Result<T, RepoError>;

/// `LIDMapping`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidMapping {
    pub lid: String,
    pub pn: String,
}

/// `validateSession`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionValidation {
    pub exists: bool,
    pub reason: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MigrationResult {
    pub migrated: usize,
    pub skipped: usize,
    pub total: usize,
}

pub struct GroupEncryption {
    pub ciphertext: Vec<u8>,
    pub sender_key_distribution_message: Vec<u8>,
}

pub struct SignalRepository {
    store: Arc<DeviceStore>,
    lock: Mutex<()>,
    /// `pn:<user>` and `lid:<user>` entries, as the LRU cache of the TypeScript (without its expiry: the
    /// store is the source of truth and a mapping does not change).
    lid_cache: Mutex<HashMap<String, String>>,
}

fn bytes_value(bytes: &[u8]) -> Option<Value> {
    Some(buffer_json(bytes))
}

impl SignalRepository {
    pub fn new(store: Arc<DeviceStore>) -> Self {
        SignalRepository {
            store,
            lock: Mutex::new(()),
            lid_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn store(&self) -> &Arc<DeviceStore> {
        &self.store
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn load_bytes(&self, kind: &str, id: &str) -> RepoResult<Option<Vec<u8>>> {
        Ok(self.store.get_key(kind, id)?.and_then(|v| buffer_from_json(&v)))
    }

    fn load_session(&self, address: &str) -> RepoResult<Option<SessionRecord>> {
        match self.load_bytes("session", address)? {
            Some(bytes) => Ok(Some(SessionRecord::deserialize(&bytes)?)),
            None => Ok(None),
        }
    }

    fn load_sender_key(&self, name: &str) -> RepoResult<Option<SenderKeyRecord>> {
        match self.load_bytes("sender-key", name)? {
            Some(bytes) => Ok(Some(SenderKeyRecord::deserialize(&bytes)?)),
            None => Ok(None),
        }
    }

    fn save_sender_key(&self, name: &str, record: &SenderKeyRecord) -> RepoResult<()> {
        self.store.set_keys(vec![(
            "sender-key".into(),
            name.into(),
            bytes_value(&record.serialize()),
        )])?;
        Ok(())
    }

    /// The session address of a JID: a phone-number JID with a known LID uses the LID address.
    pub fn session_address(&self, jid: &str) -> RepoResult<String> {
        if (is_pn_user(jid) || is_hosted_pn_user(jid))
            && let Some(decoded) = jid_decode(jid)
                && let Some(lid_user) = self
                    .store
                    .get_key("lid-mapping", &decoded.user)?
                    .and_then(|v| v.as_str().map(str::to_string))
                {
                    let server = if decoded.server == "hosted" {
                        "hosted.lid"
                    } else {
                        "lid"
                    };
                    let lid = jid_encode(&lid_user, server, decoded.device.flatten(), None);
                    return Ok(jid_to_address_string(&lid)?);
                }
        Ok(jid_to_address_string(jid)?)
    }

    pub fn jid_to_signal_address(&self, jid: &str) -> RepoResult<String> {
        Ok(jid_to_address_string(jid)?)
    }

    /// `decryptMessage` for `msg` and `pkmsg`.
    pub fn decrypt_message(&self, jid: &str, kind: &str, ciphertext: &[u8]) -> RepoResult<Vec<u8>> {
        let _guard = self.guard();
        let address = self.session_address(jid)?;
        let creds = self.store.creds();
        let identity_key = with_key_type(&creds.signed_identity_key.public)
            .map_err(SignalError::from)?
            .to_vec();
        let mut new_key_pair = generate_key_pair;
        let mut local = LocalParty {
            identity_key,
            registration_id: creds.registration_id,
            new_key_pair: &mut new_key_pair,
        };
        if kind == "msg" {
            let mut record = self
                .load_session(&address)?
                .filter(|r| !r.states.is_empty())
                .ok_or_else(|| SignalError::NoSession(address.clone()))?;
            let plaintext = decrypt_signal_message(&mut record, &mut local, ciphertext)?;
            self.store.set_keys(vec![(
                "session".into(),
                address,
                bytes_value(&record.serialize()),
            )])?;
            return Ok(plaintext);
        }
        let message = decode_pre_key_signal_message(ciphertext)?;
        let stored_identity = self.load_bytes("identity-key", &address)?;
        let identity_changed = stored_identity
            .as_ref()
            .is_some_and(|stored| *stored != message.identity_key);
        if identity_changed {
            tracing::info!("WhatsApp: an identity key changed; starting a new session record");
        }
        let mut record = if identity_changed {
            SessionRecord::default()
        } else {
            self.load_session(&address)?.unwrap_or_default()
        };
        let mut one_time_used = None;
        let result = decrypt_pre_key_signal_message(&mut record, &mut local, &message, || {
            if creds.signed_pre_key.key_id != message.signed_pre_key_id {
                tracing::warn!("WhatsApp: a pkmsg names a signed prekey that is not current");
            }
            let one_time = match message.pre_key_id {
                Some(id) => {
                    let pair = self
                        .store
                        .get_key("pre-key", &id.to_string())
                        .map_err(|e| SignalError::invalid(e.to_string()))?
                        .as_ref()
                        .and_then(key_pair_from_json)
                        .ok_or_else(|| SignalError::invalid(format!("One-time prekey {id} not found")))?;
                    one_time_used = Some(id);
                    Some(pair)
                }
                None => None,
            };
            respond_session(
                &creds.signed_identity_key.private,
                &creds.signed_pre_key.key_pair,
                one_time.as_ref(),
                &message,
            )
        })?;
        let mut writes: Vec<KeyWrite> = vec![(
            "session".into(),
            address.clone(),
            bytes_value(&record.serialize()),
        )];
        if stored_identity.is_none() || identity_changed {
            writes.push((
                "identity-key".into(),
                address,
                bytes_value(&message.identity_key),
            ));
        }
        if result.created_state
            && let Some(id) = one_time_used {
                writes.push(("pre-key".into(), id.to_string(), None));
            }
        self.store.set_keys(writes)?;
        Ok(result.plaintext)
    }

    /// `encryptMessage`.
    pub fn encrypt_message(&self, jid: &str, data: &[u8]) -> RepoResult<EncryptedMessage> {
        let _guard = self.guard();
        let address = self.session_address(jid)?;
        let creds = self.store.creds();
        let mut record = self
            .load_session(&address)?
            .filter(|r| !r.states.is_empty())
            .ok_or_else(|| SignalError::NoSession(address.clone()))?;
        let mut new_key_pair = generate_key_pair;
        let local = LocalParty {
            identity_key: with_key_type(&creds.signed_identity_key.public)
                .map_err(SignalError::from)?
                .to_vec(),
            registration_id: creds.registration_id,
            new_key_pair: &mut new_key_pair,
        };
        let result = encrypt_message(&mut record, &local, data)?;
        self.store.set_keys(vec![(
            "session".into(),
            address,
            bytes_value(&record.serialize()),
        )])?;
        Ok(result)
    }

    /// `injectE2ESession`: starts a session from a prekey bundle the server gave.
    pub fn inject_e2e_session(&self, jid: &str, bundle: &PreKeyBundle) -> RepoResult<()> {
        let _guard = self.guard();
        let address = self.session_address(jid)?;
        let creds = self.store.creds();
        let mut bundle = bundle.clone();
        if bundle.pre_key.as_ref().is_some_and(|k| k.key_id == 0) {
            bundle.pre_key = None;
        }
        let mut new_key_pair = generate_key_pair;
        let state = initiate_session(&creds.signed_identity_key.private, &bundle, &mut new_key_pair)?;
        let identity = with_key_type(&bundle.identity_key)
            .map_err(SignalError::from)?
            .to_vec();
        let stored = self.load_bytes("identity-key", &address)?;
        let changed = stored.as_ref().is_some_and(|s| *s != identity);
        let mut record = if changed {
            SessionRecord::default()
        } else {
            self.load_session(&address)?.unwrap_or_default()
        };
        record.add_current_state(state);
        self.store.set_keys(vec![
            ("session".into(), address.clone(), bytes_value(&record.serialize())),
            ("identity-key".into(), address, bytes_value(&identity)),
        ])?;
        Ok(())
    }

    /// `validateSession`.
    pub fn validate_session(&self, jid: &str) -> RepoResult<SessionValidation> {
        let address = self.session_address(jid)?;
        let current = self.load_session(&address)?.and_then(|r| r.states.into_iter().next());
        Ok(match current {
            None => SessionValidation {
                exists: false,
                reason: Some("no session"),
            },
            Some(state) if state.sending.is_none() => SessionValidation {
                exists: false,
                reason: Some("no open session"),
            },
            Some(_) => SessionValidation {
                exists: true,
                reason: None,
            },
        })
    }

    /// `deleteSession`.
    pub fn delete_session(&self, jids: &[String]) -> RepoResult<()> {
        let _guard = self.guard();
        let mut writes = Vec::new();
        for jid in jids {
            writes.push(("session".to_string(), jid_to_address_string(jid)?, None));
            writes.push(("session".to_string(), self.session_address(jid)?, None));
        }
        self.store.set_keys(writes)?;
        Ok(())
    }

    /// `migrateSession`: moves the sessions of a phone-number user (every known device) to its LID.
    pub fn migrate_session(&self, from_jid: &str, to_jid: &str) -> RepoResult<MigrationResult> {
        let (Some(from), Some(to)) = (jid_decode(from_jid), jid_decode(to_jid)) else {
            return Ok(MigrationResult::default());
        };
        let from_is_pn = is_pn_user(from_jid) || is_hosted_pn_user(from_jid);
        let to_is_lid = is_lid_user(to_jid) || is_hosted_lid_user(to_jid);
        if !from_is_pn || !to_is_lid {
            return Ok(MigrationResult::default());
        }
        let _guard = self.guard();
        let mut devices = vec![from.device_or_zero()];
        if let Some(Value::Array(list)) = self.store.get_key("device-list", &from.user)? {
            for item in list {
                let parsed = match &item {
                    Value::String(s) => s.parse::<u32>().ok(),
                    Value::Number(n) => n.as_u64().map(|n| n as u32),
                    _ => None,
                };
                if let Some(device) = parsed
                    && !devices.contains(&device) {
                        devices.push(device);
                    }
            }
        }
        let mut pairs = Vec::new();
        for device in devices {
            let pn_server = if device == 99 { "hosted" } else { from.server.as_str() };
            let lid_server = if device == 99 { "hosted.lid" } else { to.server.as_str() };
            pairs.push((
                jid_to_address_string(&jid_encode(&from.user, pn_server, Some(device), None))?,
                jid_to_address_string(&jid_encode(&to.user, lid_server, Some(device), None))?,
            ));
        }
        let mut result = MigrationResult::default();
        let mut writes = Vec::new();
        for (pn, lid) in pairs {
            let Some(record) = self.store.get_key("session", &pn)? else {
                continue;
            };
            result.total += 1;
            if self.store.get_key("session", &lid)?.is_some() {
                result.skipped += 1;
            } else {
                writes.push(("session".to_string(), lid.clone(), Some(record)));
                if let Some(identity) = self.store.get_key("identity-key", &pn)? {
                    writes.push(("identity-key".to_string(), lid, Some(identity)));
                }
                result.migrated += 1;
            }
            writes.push(("session".to_string(), pn, None));
        }
        if result.total > 0 {
            self.store.set_keys(writes)?;
        }
        Ok(result)
    }

    /// `decryptGroupMessage`.
    pub fn decrypt_group_message(&self, group: &str, author_jid: &str, msg: &[u8]) -> RepoResult<Vec<u8>> {
        let _guard = self.guard();
        let name = sender_key_name(group, &jid_to_address(author_jid)?);
        let mut record = self
            .load_sender_key(&name)?
            .ok_or_else(|| RepoError::Other(format!("No sender key record for {name}")))?;
        let plaintext = decrypt_group_message(&mut record, msg)?;
        self.save_sender_key(&name, &record)?;
        Ok(plaintext)
    }

    /// `processSenderKeyDistributionMessage`.
    pub fn process_sender_key_distribution(
        &self,
        group: Option<&str>,
        serialized: Option<&[u8]>,
        author_jid: &str,
    ) -> RepoResult<()> {
        let group = group.ok_or_else(|| RepoError::Other("Sender key distribution message has no group ID".into()))?;
        let serialized = serialized
            .ok_or_else(|| RepoError::Other("Sender key distribution message has no content".into()))?;
        let _guard = self.guard();
        let name = sender_key_name(group, &jid_to_address(author_jid)?);
        let record = process_distribution_message(self.load_sender_key(&name)?, serialized)?;
        self.save_sender_key(&name, &record)?;
        Ok(())
    }

    fn own_sender_key(&self, name: &str) -> RepoResult<SenderKeyRecord> {
        match self.load_sender_key(name)? {
            Some(record) if is_own_sender_key(&record) => Ok(record),
            _ => Ok(create_own_sender_key(None)?),
        }
    }

    /// `encryptGroupMessage`.
    pub fn encrypt_group_message(&self, group: &str, data: &[u8], me_id: &str) -> RepoResult<GroupEncryption> {
        let _guard = self.guard();
        let name = sender_key_name(group, &jid_to_address(me_id)?);
        let mut record = self.own_sender_key(&name)?;
        let sender_key_distribution_message = create_distribution_message(&mut record)?;
        let ciphertext = encrypt_group_message(&mut record, data)?;
        self.save_sender_key(&name, &record)?;
        Ok(GroupEncryption {
            ciphertext,
            sender_key_distribution_message,
        })
    }

    /// `getSenderKeyDistributionMessage`.
    pub fn sender_key_distribution_message(&self, group: &str, me_id: &str) -> RepoResult<Vec<u8>> {
        let _guard = self.guard();
        let name = sender_key_name(group, &jid_to_address(me_id)?);
        let mut record = self.own_sender_key(&name)?;
        self.save_sender_key(&name, &record)?;
        Ok(create_distribution_message(&mut record)?)
    }

    /// `hasSenderKey`.
    pub fn has_sender_key(&self, group: &str, me_id: &str) -> RepoResult<bool> {
        let name = sender_key_name(group, &jid_to_address(me_id)?);
        Ok(self.load_sender_key(&name)?.is_some_and(|r| is_own_sender_key(&r)))
    }

    // ---- LID mapping store ----

    fn cache_get(&self, key: &str) -> Option<String> {
        self.lid_cache.lock().unwrap_or_else(|p| p.into_inner()).get(key).cloned()
    }

    fn cache_pair(&self, pn_user: &str, lid_user: &str) {
        let mut cache = self.lid_cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.insert(format!("pn:{pn_user}"), lid_user.to_string());
        cache.insert(format!("lid:{lid_user}"), pn_user.to_string());
    }

    /// `storeLIDPNMappings`.
    pub fn store_lid_pn_mappings(&self, pairs: &[LidMapping]) -> RepoResult<()> {
        let mut validated = Vec::new();
        for LidMapping { lid, pn } in pairs {
            if !((is_lid_user(lid) && is_pn_user(pn)) || (is_pn_user(lid) && is_lid_user(pn))) {
                tracing::warn!("WhatsApp: an invalid LID-PN mapping was left out");
                continue;
            }
            let (Some(lid_decoded), Some(pn_decoded)) = (jid_decode(lid), jid_decode(pn)) else {
                continue;
            };
            validated.push((pn_decoded.user, lid_decoded.user));
        }
        let mut pair_map: BTreeMap<String, String> = BTreeMap::new();
        for (pn_user, lid_user) in validated {
            let existing = match self.cache_get(&format!("pn:{pn_user}")) {
                Some(found) => Some(found),
                None => {
                    let stored = self
                        .store
                        .get_key("lid-mapping", &pn_user)?
                        .and_then(|v| v.as_str().map(str::to_string));
                    if let Some(found) = &stored {
                        self.cache_pair(&pn_user, found);
                    }
                    stored
                }
            };
            if existing.as_deref() == Some(lid_user.as_str()) {
                continue;
            }
            pair_map.insert(pn_user, lid_user);
        }
        if pair_map.is_empty() {
            return Ok(());
        }
        let mut writes = Vec::new();
        for (pn_user, lid_user) in &pair_map {
            writes.push(("lid-mapping".to_string(), pn_user.clone(), Some(Value::String(lid_user.clone()))));
            writes.push((
                "lid-mapping".to_string(),
                format!("{lid_user}_reverse"),
                Some(Value::String(pn_user.clone())),
            ));
        }
        self.store.set_keys(writes)?;
        for (pn_user, lid_user) in &pair_map {
            self.cache_pair(pn_user, lid_user);
        }
        Ok(())
    }

    fn lid_user_for(&self, pn_user: &str) -> RepoResult<Option<String>> {
        if let Some(found) = self.cache_get(&format!("pn:{pn_user}")) {
            return Ok(Some(found));
        }
        let stored = self
            .store
            .get_key("lid-mapping", pn_user)?
            .and_then(|v| v.as_str().map(str::to_string));
        if let Some(found) = &stored {
            self.cache_pair(pn_user, found);
        }
        Ok(stored)
    }

    /// `getLIDForPN` from the store only. `None` means the store has no mapping; the client may then ask
    /// the server (USync, `pnFromLIDUSync`).
    pub fn lid_for_pn(&self, pn: &str) -> RepoResult<Option<String>> {
        if !is_pn_user(pn) && !is_hosted_pn_user(pn) {
            return Ok(None);
        }
        let Some(decoded) = jid_decode(pn) else { return Ok(None) };
        let Some(lid_user) = self.lid_user_for(&decoded.user)? else {
            return Ok(None);
        };
        if lid_user.is_empty() {
            return Ok(None);
        }
        let device = decoded.device_or_zero();
        let server = if decoded.server == "hosted" { "hosted.lid" } else { "lid" };
        Ok(Some(if device != 0 {
            format!("{lid_user}:{device}@{server}")
        } else {
            format!("{lid_user}@{server}")
        }))
    }

    /// `getPNForLID`. The TypeScript always writes the device, also `:0`.
    pub fn pn_for_lid(&self, lid: &str) -> RepoResult<Option<String>> {
        if !is_lid_user(lid) {
            return Ok(None);
        }
        let Some(decoded) = jid_decode(lid) else { return Ok(None) };
        let pn_user = match self.cache_get(&format!("lid:{}", decoded.user)) {
            Some(found) => Some(found),
            None => {
                let stored = self
                    .store
                    .get_key("lid-mapping", &format!("{}_reverse", decoded.user))?
                    .and_then(|v| v.as_str().map(str::to_string));
                if let Some(found) = &stored {
                    self.cache_pair(found, &decoded.user);
                }
                stored
            }
        };
        let Some(pn_user) = pn_user.filter(|p| !p.is_empty()) else {
            return Ok(None);
        };
        let server = if decoded.domain_type == Some(DOMAIN_HOSTED_LID) {
            "hosted"
        } else {
            "s.whatsapp.net"
        };
        Ok(Some(format!("{pn_user}:{}@{server}", decoded.device_or_zero())))
    }

    /// The LID of a phone-number user, normalized (`jidNormalizedUser`), when the store knows it.
    pub fn normalized_lid_for_pn(&self, pn: &str) -> RepoResult<Option<String>> {
        Ok(self.lid_for_pn(pn)?.map(|lid| jid_normalized_user(&lid)))
    }

    // ---- prekeys ----

    /// `getNextPreKeys`: makes the missing prekeys and returns the credentials update and the keys to upload.
    pub fn next_pre_keys(&self, count: u32) -> RepoResult<Vec<(u32, KeyPair)>> {
        let _guard = self.guard();
        let creds = self.store.creds();
        let available = creds.next_pre_key_id as i64 - creds.first_unuploaded_pre_key_id as i64;
        let remaining = count as i64 - available;
        let last_pre_key_id = creds.next_pre_key_id as i64 + remaining - 1;
        let mut writes = Vec::new();
        if remaining > 0 {
            for id in creds.next_pre_key_id as i64..=last_pre_key_id {
                writes.push((
                    "pre-key".to_string(),
                    id.to_string(),
                    Some(key_pair_to_json(&generate_key_pair())),
                ));
            }
        }
        self.store.set_keys(writes)?;
        let next = std::cmp::max(last_pre_key_id + 1, creds.next_pre_key_id as i64) as u32;
        let first = std::cmp::max(creds.first_unuploaded_pre_key_id as i64, last_pre_key_id + 1) as u32;
        let start = creds.first_unuploaded_pre_key_id;
        self.store
            .update_creds(|c| {
                c.next_pre_key_id = next;
                c.first_unuploaded_pre_key_id = first;
            })?;
        let ids: Vec<String> = (start..start + count).map(|id| id.to_string()).collect();
        let mut keys: Vec<(u32, KeyPair)> = self
            .store
            .get_keys("pre-key", &ids)?
            .into_iter()
            .filter_map(|(id, value)| Some((id.parse().ok()?, key_pair_from_json(&value)?)))
            .collect();
        keys.sort_by_key(|(id, _)| *id);
        Ok(keys)
    }

    /// Whether the newest prekey made so far is still in the store (`verifyCurrentPreKeyExists`).
    pub fn current_pre_key_exists(&self) -> RepoResult<(bool, u32)> {
        let creds = self.store.creds();
        let current = creds.next_pre_key_id.saturating_sub(1);
        if current == 0 {
            return Ok((false, 0));
        }
        Ok((self.store.get_key("pre-key", &current.to_string())?.is_some(), current))
    }
}
