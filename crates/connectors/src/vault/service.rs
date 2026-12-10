use super::csv::{ParsedCsv, parse_login_csv};
use super::inputs::{
    ContactFields, SaveInput, SaveItem, SaveScope, SecretField, SecretRequest, VAULT_AGENT_SCOPE_LIMIT, VAULT_NOTES_LIMIT,
    VAULT_PASSWORD_LIMIT, VAULT_TEXT_LIMIT, vault_website,
};
use super::store::{Change, StoredApiKey, StoredCard, StoredContact, StoredLogin, VaultRecord, VaultStore};
use super::totp::{normalize_two_step_key, parse_two_step_key, two_step_code, two_step_key_secret, two_step_remaining_ms};
use crate::cipher::SecretCipher;
use crate::error::ConnError;
use crate::events::Events;
use codebot_catalog::password::website_url;
use codebot_catalog::skills::js_trim;
use codebot_services::js_len;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex, PoisonError};

pub const CHANGED: &str = "vault:changed";
pub const VAULT_CSV_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultStatus {
    Ready,
    Unavailable,
    Unreadable,
}

impl VaultStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Unavailable => "unavailable",
            Self::Unreadable => "unreadable",
        }
    }
}

fn refuse(key: &str) -> ConnError {
    ConnError::text(key)
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn card_brand(number: &str) -> Option<&'static str> {
    let digit = |index: usize| number.as_bytes().get(index).copied();
    let starts = |prefix: &str| number.starts_with(prefix);
    if starts("4") {
        return Some("visa");
    }
    let two = number.get(..2).and_then(|head| head.parse::<u32>().ok());
    let three = number.get(..3).and_then(|head| head.parse::<u32>().ok());
    let four = number.get(..4).and_then(|head| head.parse::<u32>().ok());
    let all_digits = |count: usize| (0..count).all(|index| digit(index).is_some_and(|b| b.is_ascii_digit()));
    let mastercard = (all_digits(2) && two.is_some_and(|n| (51..=55).contains(&n)))
        || (all_digits(3) && three.is_some_and(|n| (222..=229).contains(&n) || (230..=269).contains(&n) || n == 270 || n == 271))
        || (all_digits(4) && four == Some(2720));
    if mastercard {
        return Some("mastercard");
    }
    if starts("34") || starts("37") {
        return Some("amex");
    }
    if starts("6011") || starts("65") || (all_digits(3) && three.is_some_and(|n| (644..=649).contains(&n))) {
        return Some("discover");
    }
    None
}

fn js_slice_end(text: &str, count: usize) -> &str {
    let units: Vec<(usize, char)> = text.char_indices().collect();
    let mut taken = 0;
    let mut start = text.len();
    for (index, c) in units.iter().rev() {
        let width = c.len_utf16();
        if taken + width > count {
            break;
        }
        taken += width;
        start = *index;
    }
    &text[start..]
}

fn js_slice_start(text: &str, count: usize) -> &str {
    let mut taken = 0;
    for (index, c) in text.char_indices() {
        let width = c.len_utf16();
        if taken + width > count {
            return &text[..index];
        }
        taken += width;
    }
    text
}

fn login_title(website: &str) -> String {
    website_url(website).and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| website.to_owned())
}

fn scheme_of(website: &str) -> Option<String> {
    website_url(website).map(|url| url.scheme().to_owned())
}

fn same_scheme(left: &str, right: &str) -> bool {
    scheme_of(left) == scheme_of(right)
}

fn url_host(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn login_host(website: &str) -> Option<String> {
    website_url(website).map(|url| {
        let host = url_host(&url);
        host.strip_prefix("www.").map(str::to_owned).unwrap_or(host)
    })
}

fn origin_of(existing: Option<Option<&String>>, added_by: Option<&str>) -> Option<String> {
    match existing {
        Some(name) => name.cloned(),
        None => added_by.map(str::to_owned),
    }
}

fn scope_of(existing: Option<Option<&Vec<String>>>, input: &SaveScope) -> Option<Vec<String>> {
    match input {
        SaveScope::Absent => existing.flatten().cloned(),
        SaveScope::Everyone => None,
        SaveScope::Agents(agents) => Some(agents.clone()),
    }
}

fn same_reader(a: Option<&Vec<String>>, b: Option<&Vec<String>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.iter().any(|agent| b.contains(agent)),
        (a, b) => a.is_none() && b.is_none(),
    }
}

fn replace_or_add<T: Clone>(items: &[T], item: T, id_of: impl Fn(&T) -> &str) -> Vec<T> {
    let id = id_of(&item).to_owned();
    if items.iter().any(|current| id_of(current) == id) {
        items.iter().map(|current| if id_of(current) == id { item.clone() } else { current.clone() }).collect()
    } else {
        let mut next = items.to_vec();
        next.push(item);
        next
    }
}

fn find<'a, T>(items: &'a [T], id: &str, id_of: impl Fn(&T) -> &str) -> Result<&'a T, ConnError> {
    items.iter().find(|item| id_of(item) == id).ok_or_else(|| refuse("error.vault.itemMissing"))
}

fn item_exists(record: &VaultRecord, id: &str) -> bool {
    record.logins.iter().any(|item| item.id == id)
        || record.cards.iter().any(|item| item.id == id)
        || record.contacts.iter().any(|item| item.id == id)
        || record.api_keys.iter().any(|item| item.id == id)
}

fn without(record: &VaultRecord, id: &str) -> VaultRecord {
    VaultRecord {
        logins: record.logins.iter().filter(|item| item.id != id).cloned().collect(),
        cards: record
            .cards
            .iter()
            .filter(|item| item.id != id)
            .map(|card| {
                let mut card = card.clone();
                if card.billing_contact_id.as_deref() == Some(id) {
                    card.billing_contact_id = None;
                }
                card
            })
            .collect(),
        contacts: record.contacts.iter().filter(|item| item.id != id).cloned().collect(),
        api_keys: record.api_keys.iter().filter(|item| item.id != id).cloned().collect(),
    }
}

fn same_login_edits(record: &VaultRecord, input: &SaveInput, allows: &dyn Fn(&StoredLogin) -> bool) -> Vec<SaveInput> {
    let SaveItem::Login { id: None, website, notes, password: Some(password), two_step_key, username } = &input.item else {
        return Vec::new();
    };
    let Some(host) = login_host(website) else {
        return Vec::new();
    };
    record
        .logins
        .iter()
        .filter(|login| allows(login) && &login.username == username && login_host(&login.website).as_deref() == Some(host.as_str()) && same_scheme(&login.website, website))
        .enumerate()
        .map(|(index, login)| {
            let scope = match (&input.scope, &login.agents) {
                (SaveScope::Agents(agents), Some(saved)) if index == 0 => {
                    let mut merged: Vec<String> = Vec::new();
                    for agent in agents.iter().chain(saved.iter()) {
                        if !merged.contains(agent) {
                            merged.push(agent.clone());
                        }
                    }
                    merged.truncate(VAULT_AGENT_SCOPE_LIMIT);
                    SaveScope::Agents(merged)
                }
                _ => SaveScope::Absent,
            };
            SaveInput {
                item: SaveItem::Login {
                    id: Some(login.id.clone()),
                    website: login.website.clone(),
                    username: login.username.clone(),
                    notes: if notes.is_empty() { login.notes.clone() } else { notes.clone() },
                    password: Some(password.clone()),
                    two_step_key: two_step_key.clone(),
                },
                scope,
            }
        })
        .collect()
}

fn put_login(record: &VaultRecord, input: &SaveInput, added_by: Option<&str>) -> Result<StoredLogin, ConnError> {
    let SaveItem::Login { id, website, username, notes, password, two_step_key } = &input.item else {
        unreachable!("a login input");
    };
    let existing = id.as_deref().map(|id| find(&record.logins, id, |item| &item.id)).transpose()?;
    let password = password.clone().or_else(|| existing.map(|login| login.password.clone())).filter(|password| !password.is_empty());
    let Some(password) = password else {
        return Err(refuse("error.vault.passwordRequired"));
    };
    let two_step_key = match two_step_key {
        None => existing.and_then(|login| login.two_step_key.clone()),
        Some(key) => Some(key.clone()),
    };
    Ok(StoredLogin {
        id: existing.map_or_else(uuid, |login| login.id.clone()),
        website: website.clone(),
        username: username.clone(),
        password,
        notes: notes.clone(),
        two_step_key: two_step_key.filter(|key| !key.is_empty()),
        added_by: origin_of(existing.map(|login| login.added_by.as_ref()), added_by),
        agents: scope_of(existing.map(|login| login.agents.as_ref()), &input.scope),
    })
}

fn put_card(record: &VaultRecord, input: &SaveInput, added_by: Option<&str>) -> Result<StoredCard, ConnError> {
    let SaveItem::Card { id, label, name_on_card, exp_month, exp_year, billing_contact_id, number, security_code, fill_sites } = &input.item else {
        unreachable!("a card input");
    };
    let existing = id.as_deref().map(|id| find(&record.cards, id, |item| &item.id)).transpose()?;
    let number = number.clone().or_else(|| existing.map(|card| card.number.clone())).filter(|number| !number.is_empty());
    let Some(number) = number else {
        return Err(refuse("error.vault.cardNumberInvalid"));
    };
    if let Some(contact) = billing_contact_id
        && !record.contacts.iter().any(|item| &item.id == contact)
    {
        return Err(refuse("error.vault.contactMissing"));
    }
    let kept_sites: Vec<_> = existing
        .and_then(|card| card.fill_sites.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|site| fill_sites.as_ref().is_none_or(|kept| kept.contains(&site.page)))
        .collect();
    Ok(StoredCard {
        id: existing.map_or_else(uuid, |card| card.id.clone()),
        label: label.clone(),
        name_on_card: name_on_card.clone(),
        number,
        exp_month: *exp_month as f64,
        exp_year: *exp_year as f64,
        security_code: security_code.clone().or_else(|| existing.map(|card| card.security_code.clone())).unwrap_or_default(),
        billing_contact_id: billing_contact_id.clone(),
        fill_sites: (!kept_sites.is_empty()).then_some(kept_sites),
        added_by: origin_of(existing.map(|card| card.added_by.as_ref()), added_by),
        agents: scope_of(existing.map(|card| card.agents.as_ref()), &input.scope),
    })
}

fn put_contact(record: &VaultRecord, input: &SaveInput, added_by: Option<&str>) -> Result<StoredContact, ConnError> {
    let SaveItem::Contact { id, fields } = &input.item else {
        unreachable!("a contact input");
    };
    let existing = id.as_deref().map(|id| find(&record.contacts, id, |item| &item.id)).transpose()?;
    let ContactFields { label, full_name, address, address2, city, region, postal_code, country, phone, email } = fields.clone();
    Ok(StoredContact {
        id: existing.map_or_else(uuid, |contact| contact.id.clone()),
        label,
        full_name,
        address,
        address2,
        city,
        region,
        postal_code,
        country,
        phone,
        email,
        added_by: origin_of(existing.map(|contact| contact.added_by.as_ref()), added_by),
        agents: scope_of(existing.map(|contact| contact.agents.as_ref()), &input.scope),
    })
}

fn put_api_key(record: &VaultRecord, input: &SaveInput, added_by: Option<&str>) -> Result<StoredApiKey, ConnError> {
    let SaveItem::ApiKey { id, name, notes, key } = &input.item else {
        unreachable!("an API key input");
    };
    let existing = id.as_deref().map(|id| find(&record.api_keys, id, |item| &item.id)).transpose()?;
    let key = key.clone().or_else(|| existing.map(|item| item.key.clone())).filter(|key| !key.is_empty());
    let Some(key) = key else {
        return Err(refuse("error.vault.apiKeyRequired"));
    };
    let agents = scope_of(existing.map(|item| item.agents.as_ref()), &input.scope);
    let other = record
        .api_keys
        .iter()
        .any(|item| &item.name == name && Some(item.id.as_str()) != existing.map(|item| item.id.as_str()) && same_reader(agents.as_ref(), item.agents.as_ref()));
    if other {
        return Err(refuse(if agents.is_none() { "error.vault.apiKeyNameTaken" } else { "error.vault.apiKeyAgentTaken" }));
    }
    Ok(StoredApiKey {
        id: existing.map_or_else(uuid, |item| item.id.clone()),
        name: name.clone(),
        key,
        notes: notes.clone(),
        added_by: origin_of(existing.map(|item| item.added_by.as_ref()), added_by),
        agents,
    })
}

pub fn put(record: &VaultRecord, input: &SaveInput, added_by: Option<&str>) -> Result<(VaultRecord, String), ConnError> {
    let mut next = record.clone();
    let id = match &input.item {
        SaveItem::Login { .. } => {
            let login = put_login(record, input, added_by)?;
            let id = login.id.clone();
            next.logins = replace_or_add(&record.logins, login, |item| &item.id);
            id
        }
        SaveItem::Card { .. } => {
            let card = put_card(record, input, added_by)?;
            let id = card.id.clone();
            next.cards = replace_or_add(&record.cards, card, |item| &item.id);
            id
        }
        SaveItem::Contact { .. } => {
            let contact = put_contact(record, input, added_by)?;
            let id = contact.id.clone();
            next.contacts = replace_or_add(&record.contacts, contact, |item| &item.id);
            id
        }
        SaveItem::ApiKey { .. } => {
            let api_key = put_api_key(record, input, added_by)?;
            let id = api_key.id.clone();
            next.api_keys = replace_or_add(&record.api_keys, api_key, |item| &item.id);
            id
        }
    };
    Ok((next, id))
}

pub fn put_new(record: &VaultRecord, input: &SaveInput, allows: &dyn Fn(&StoredLogin) -> bool, added_by: Option<&str>) -> Result<(VaultRecord, String), ConnError> {
    let edits = same_login_edits(record, input, allows);
    let Some(first) = edits.first().and_then(|edit| edit.item.id().map(str::to_owned)) else {
        return put(record, input, added_by);
    };
    let mut next = record.clone();
    for edit in &edits {
        next = put(&next, edit, added_by)?.0;
    }
    Ok((next, first))
}

fn insert_scope(map: &mut Map<String, Value>, added_by: Option<&String>, agents: Option<&Vec<String>>) {
    if let Some(name) = added_by {
        map.insert("addedBy".into(), json!(name));
    }
    if let Some(agents) = agents {
        map.insert("agents".into(), json!(agents));
    }
}

fn number(value: f64) -> Value {
    codebot_services::js::number_value(value)
}

pub fn summary(record: &VaultRecord) -> Vec<Value> {
    let mut items = Vec::new();
    for login in &record.logins {
        let mut map = Map::new();
        map.insert("id".into(), json!(login.id));
        insert_scope(&mut map, login.added_by.as_ref(), login.agents.as_ref());
        map.insert("kind".into(), json!("login"));
        map.insert("website".into(), json!(login.website));
        map.insert("username".into(), json!(login.username));
        map.insert("notes".into(), json!(login.notes));
        map.insert("hasPassword".into(), json!(!login.password.is_empty()));
        map.insert("hasTwoStep".into(), json!(login.two_step_key.as_deref().is_some_and(|key| !key.is_empty())));
        items.push(Value::Object(map));
    }
    for card in &record.cards {
        let mut map = Map::new();
        map.insert("id".into(), json!(card.id));
        insert_scope(&mut map, card.added_by.as_ref(), card.agents.as_ref());
        map.insert("kind".into(), json!("card"));
        map.insert("label".into(), json!(card.label));
        map.insert("nameOnCard".into(), json!(card.name_on_card));
        map.insert("brand".into(), json!(card_brand(&card.number)));
        map.insert("last4".into(), json!(js_slice_end(&card.number, 4)));
        map.insert("expMonth".into(), number(card.exp_month));
        map.insert("expYear".into(), number(card.exp_year));
        map.insert("billingContactId".into(), json!(card.billing_contact_id));
        map.insert("fillSites".into(), json!(card.fill_sites.iter().flatten().map(|site| site.page.clone()).collect::<Vec<_>>()));
        items.push(Value::Object(map));
    }
    for contact in &record.contacts {
        let mut map = Map::new();
        map.insert("id".into(), json!(contact.id));
        for (name, value) in [
            ("label", &contact.label),
            ("fullName", &contact.full_name),
            ("address", &contact.address),
            ("address2", &contact.address2),
            ("city", &contact.city),
            ("region", &contact.region),
            ("postalCode", &contact.postal_code),
            ("country", &contact.country),
            ("phone", &contact.phone),
            ("email", &contact.email),
        ] {
            map.insert(name.into(), json!(value));
        }
        insert_scope(&mut map, contact.added_by.as_ref(), contact.agents.as_ref());
        map.insert("kind".into(), json!("contact"));
        items.push(Value::Object(map));
    }
    for api_key in &record.api_keys {
        let mut map = Map::new();
        map.insert("id".into(), json!(api_key.id));
        insert_scope(&mut map, api_key.added_by.as_ref(), api_key.agents.as_ref());
        map.insert("kind".into(), json!("apiKey"));
        map.insert("name".into(), json!(api_key.name));
        map.insert("notes".into(), json!(api_key.notes));
        map.insert("hasKey".into(), json!(!api_key.key.is_empty()));
        items.push(Value::Object(map));
    }
    items
}

pub struct ImportCount {
    pub imported: usize,
    pub skipped: usize,
}

pub fn import_rows(record: &VaultRecord, parsed: &ParsedCsv) -> (Change, ImportCount) {
    let mut logins = record.logins.clone();
    let mut imported = 0;
    let mut skipped = parsed.other_rows;
    for row in &parsed.logins {
        let website = vault_website(&row.website);
        let valid = website.as_deref().is_some_and(|website| js_len(website) <= VAULT_TEXT_LIMIT)
            && !js_trim(&row.password).is_empty()
            && js_len(&row.username) <= VAULT_TEXT_LIMIT
            && js_len(&row.password) <= VAULT_PASSWORD_LIMIT;
        let Some(website) = website.filter(|_| valid) else {
            skipped += 1;
            continue;
        };
        let two_step_key = if row.two_step_key.is_empty() { None } else { normalize_two_step_key(&row.two_step_key) };
        let title = login_title(&website);
        let duplicate = logins.iter().position(|login| {
            login_title(&login.website) == title && same_scheme(&login.website, &website) && login.username == row.username && login.password == row.password
        });
        if let Some(index) = duplicate {
            let saved = &logins[index];
            let missing_key = saved.two_step_key.as_deref().is_none_or(str::is_empty);
            match two_step_key {
                Some(key) if missing_key => {
                    logins[index].two_step_key = Some(key);
                    imported += 1;
                }
                _ => skipped += 1,
            }
            continue;
        }
        logins.push(StoredLogin {
            id: uuid(),
            website,
            username: row.username.clone(),
            password: row.password.clone(),
            notes: js_slice_start(&row.notes, VAULT_NOTES_LIMIT).to_owned(),
            two_step_key,
            added_by: None,
            agents: None,
        });
        imported += 1;
    }
    let change = if imported > 0 { Change::Next(VaultRecord { logins, ..record.clone() }) } else { Change::Same };
    (change, ImportCount { imported, skipped })
}

/// Groups of four characters with a space between (`value.replace(/(.{4})(?=.)/gu, "$1 ")`).
fn grouped(value: &str, separator: char) -> String {
    let mut out = String::with_capacity(value.len() + value.len() / 4);
    for (index, character) in value.chars().enumerate() {
        if index > 0 && index % 4 == 0 {
            out.push(separator);
        }
        out.push(character);
    }
    out
}

/// `registerSecrets(record)` of src/main/vault-service.ts: every secret of the vault goes to the log and transcript
/// redaction (the passwords, the two-step keys and their grouped forms, the card numbers with spaces and dashes, the API
/// keys).
pub fn register_secrets(record: &VaultRecord) {
    use codebot_runtime::redaction::register_secret_values;
    register_secret_values(record.logins.iter().map(|login| login.password.as_str()), true);
    let two_step: Vec<String> = record
        .logins
        .iter()
        .filter_map(|login| login.two_step_key.as_deref().filter(|key| !key.is_empty()))
        .filter_map(|key| {
            let secret = two_step_key_secret(key)?;
            let spaced = grouped(&secret, ' ');
            Some([key.to_owned(), secret.to_lowercase(), secret, spaced.to_lowercase(), spaced])
        })
        .flatten()
        .collect();
    register_secret_values(two_step.iter().map(String::as_str), false);
    let numbers: Vec<String> = record.cards.iter().flat_map(|card| [card.number.clone(), grouped(&card.number, ' '), grouped(&card.number, '-')]).collect();
    register_secret_values(numbers.iter().map(String::as_str), false);
    register_secret_values(record.api_keys.iter().map(|item| item.key.as_str()), true);
}

pub struct VaultService {
    store: Arc<VaultStore>,
    cipher: Arc<dyn SecretCipher>,
    status: Mutex<VaultStatus>,
    loading: tokio::sync::Mutex<()>,
    events: Arc<Events>,
}

impl VaultService {
    pub fn new(store: VaultStore, cipher: Arc<dyn SecretCipher>, events: Arc<Events>) -> Arc<Self> {
        Arc::new(Self { store: Arc::new(store), cipher, status: Mutex::new(VaultStatus::Ready), loading: tokio::sync::Mutex::new(()), events })
    }

    pub fn status(&self) -> VaultStatus {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_status(&self, status: VaultStatus) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }

    pub fn load(&self) -> VaultStatus {
        if !self.cipher.can_persist() {
            if self.status() != VaultStatus::Unavailable {
                tracing::warn!(target: "vault", "The secret storage of this computer is not available, so the Vault is closed.");
            }
            self.set_status(VaultStatus::Unavailable);
            return VaultStatus::Unavailable;
        }
        let status = if self.store.load() { VaultStatus::Ready } else { VaultStatus::Unreadable };
        self.set_status(status);
        register_secrets(&self.store.read());
        status
    }

    pub async fn load_async(self: &Arc<Self>) -> VaultStatus {
        let service = Arc::clone(self);
        tokio::task::spawn_blocking(move || service.load()).await.unwrap_or(VaultStatus::Unreadable)
    }

    pub fn state(&self) -> Value {
        let status = self.status();
        let items = if status == VaultStatus::Ready { summary(&self.store.read()) } else { Vec::new() };
        json!({ "status": status.name(), "items": items, "agentScope": true })
    }

    async fn emit(&self) {
        self.events.send(CHANGED, self.state());
    }

    pub async fn reload(self: &Arc<Self>) -> Value {
        let _permit = self.loading.lock().await;
        let before = self.status();
        if before != VaultStatus::Ready && self.load_async().await != before {
            self.emit().await;
        }
        self.state()
    }

    fn require_change(&self) -> Result<(), ConnError> {
        match self.status() {
            VaultStatus::Unavailable => Err(refuse("error.vault.unavailable")),
            VaultStatus::Unreadable => Err(refuse("error.vault.unreadable")),
            VaultStatus::Ready => Ok(()),
        }
    }

    async fn change<F>(&self, change: F) -> Result<(), ConnError>
    where
        F: FnOnce(&VaultRecord) -> Result<Change, ConnError> + Send + 'static,
    {
        self.require_change()?;
        if let Some(next) = self.store.update(change).await? {
            register_secrets(&next);
            self.emit().await;
        }
        Ok(())
    }

    pub async fn save(&self, input: SaveInput) -> Result<Value, ConnError> {
        self.change(move |record| put_new(record, &input, &|_| true, None).map(|(next, _)| Change::Next(next))).await?;
        Ok(self.state())
    }

    pub async fn delete(&self, id: String) -> Result<Value, ConnError> {
        self.change(move |record| if item_exists(record, &id) { Ok(Change::Next(without(record, &id))) } else { Err(refuse("error.vault.itemMissing")) }).await?;
        Ok(self.state())
    }

    pub fn reveal(&self, request: &SecretRequest) -> Result<String, ConnError> {
        self.require_change()?;
        let record = self.store.read();
        let found = match request.field {
            SecretField::Password => record.logins.iter().find(|item| item.id == request.id).map(|login| login.password.clone()),
            SecretField::Number | SecretField::SecurityCode => record.cards.iter().find(|item| item.id == request.id).map(|card| {
                if request.field == SecretField::Number { card.number.clone() } else { card.security_code.clone() }
            }),
            SecretField::Key => record.api_keys.iter().find(|item| item.id == request.id).map(|item| item.key.clone()),
        };
        found.ok_or_else(|| refuse("error.vault.itemMissing"))
    }

    pub async fn import_csv(&self, source: String) -> Result<Value, ConnError> {
        let parsed = parse_login_csv(&source)?;
        let counts = Arc::new(Mutex::new((0usize, 0usize)));
        let seen = Arc::clone(&counts);
        self.change(move |record| {
            let (change, count) = import_rows(record, &parsed);
            *seen.lock().unwrap_or_else(PoisonError::into_inner) = (count.imported, count.skipped);
            Ok(change)
        })
        .await?;
        let (imported, skipped) = *counts.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(json!({ "imported": imported, "skipped": skipped, "state": self.state() }))
    }

    pub async fn reset(self: &Arc<Self>) -> Result<Value, ConnError> {
        let _permit = self.loading.lock().await;
        let cipher = Arc::clone(&self.cipher);
        let can_persist = tokio::task::spawn_blocking(move || cipher.can_persist()).await.unwrap_or(false);
        if !can_persist {
            self.set_status(VaultStatus::Unavailable);
            return Ok(self.state());
        }
        self.store.clear().await?;
        self.set_status(VaultStatus::Ready);
        self.emit().await;
        Ok(self.state())
    }

    pub fn codes_at(&self, at: u64) -> Value {
        if self.status() != VaultStatus::Ready {
            return json!({ "codes": [] });
        }
        let codes: Vec<Value> = self
            .store
            .read()
            .logins
            .iter()
            .filter_map(|login| {
                let key = parse_two_step_key(login.two_step_key.as_deref().filter(|key| !key.is_empty())?)?;
                Some(json!({
                    "id": login.id,
                    "code": two_step_code(&key, at),
                    "period": key.period,
                    "remainingMs": two_step_remaining_ms(key.period, at),
                }))
            })
            .collect();
        json!({ "codes": codes })
    }

    pub fn codes(&self) -> Value {
        self.codes_at(crate::serde_js::now_ms())
    }

    pub fn record(&self) -> Arc<VaultRecord> {
        self.store.read()
    }
}
