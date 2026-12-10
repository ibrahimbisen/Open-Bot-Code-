use super::totp::{TWO_STEP_KEY_LIMIT, normalize_two_step_key};
use crate::error::ConnError;
use codebot_catalog::password::website_url;
use codebot_catalog::skills::js_trim;
use codebot_services::js_len;
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

pub const VAULT_TEXT_LIMIT: usize = 512;
pub const VAULT_FILL_SITE_LIMIT: usize = 100;
pub const VAULT_NOTES_LIMIT: usize = 4096;
pub const VAULT_PASSWORD_LIMIT: usize = 1024;
pub const VAULT_API_KEY_LIMIT: usize = 8192;
pub const VAULT_AGENT_SCOPE_LIMIT: usize = 1_000;
pub const VAULT_AGENT_ID_LIMIT: usize = 128;

static API_KEY_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]{0,63}$").expect("name regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretField {
    Password,
    Number,
    SecurityCode,
    Key,
}

impl SecretField {
    pub fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Number => "number",
            Self::SecurityCode => "securityCode",
            Self::Key => "key",
        }
    }

    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "password" => Some(Self::Password),
            "number" => Some(Self::Number),
            "securityCode" => Some(Self::SecurityCode),
            "key" => Some(Self::Key),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRequest {
    pub id: String,
    pub field: SecretField,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactFields {
    pub label: String,
    pub full_name: String,
    pub address: String,
    pub address2: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
    pub phone: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveItem {
    Login {
        id: Option<String>,
        website: String,
        username: String,
        notes: String,
        password: Option<String>,
        two_step_key: Option<String>,
    },
    Card {
        id: Option<String>,
        label: String,
        name_on_card: String,
        exp_month: i64,
        exp_year: i64,
        billing_contact_id: Option<String>,
        number: Option<String>,
        security_code: Option<String>,
        fill_sites: Option<Vec<String>>,
    },
    Contact {
        id: Option<String>,
        fields: ContactFields,
    },
    ApiKey {
        id: Option<String>,
        name: String,
        notes: String,
        key: Option<String>,
    },
}

impl SaveItem {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Login { id, .. } | Self::Card { id, .. } | Self::Contact { id, .. } | Self::ApiKey { id, .. } => id.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveScope {
    Absent,
    Everyone,
    Agents(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveInput {
    pub item: SaveItem,
    pub scope: SaveScope,
}

fn value_too_long() -> ConnError {
    ConnError::text("error.vault.valueTooLong")
}

fn raw_text<'a>(value: Option<&'a Value>, field: &str, limit: usize) -> Result<&'a str, ConnError> {
    let text = value.and_then(Value::as_str).ok_or_else(|| ConnError::new(format!("{field} must be a string.")))?;
    if js_len(text) > limit {
        return Err(value_too_long());
    }
    Ok(text)
}

fn text(value: Option<&Value>, field: &str, limit: usize) -> Result<String, ConnError> {
    raw_text(value, field, limit).map(|text| js_trim(text).to_owned())
}

fn nullable_text(value: Option<&Value>, field: &str, limit: usize) -> Result<Option<String>, ConnError> {
    match value {
        Some(Value::Null) => Ok(None),
        other => text(other, field, limit).map(Some),
    }
}

fn id(value: Option<&Value>) -> Result<Option<String>, ConnError> {
    match value {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() && js_len(text) <= 64 => Ok(Some(text.clone())),
        _ => Err(ConnError::new("id is invalid.")),
    }
}

pub fn is_web_protocol(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

pub fn vault_website(value: &str) -> Option<String> {
    let trimmed = js_trim(value);
    let url = website_url(trimmed)?;
    let hostname = url.host_str().unwrap_or_default();
    let valid = is_web_protocol(&url) && !hostname.is_empty() && url.username().is_empty() && url.password().is_none_or(str::is_empty);
    valid.then(|| trimmed.to_owned())
}

fn card_number(value: &str) -> Option<String> {
    let digits: String = value.chars().filter(|c| *c != '-' && !codebot_catalog::is_js_space(*c)).collect();
    if !(12..=19).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut sum = 0u32;
    for (index, byte) in digits.bytes().rev().enumerate() {
        let mut digit = u32::from(byte - b'0');
        if index % 2 == 1 {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
    }
    sum.is_multiple_of(10).then_some(digits)
}

fn integer(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number.fract() == 0.0).then_some(number)
}

fn expiry(month: Option<&Value>, year: Option<&Value>) -> Result<(i64, i64), ConnError> {
    match (integer(month), integer(year)) {
        (Some(month), Some(year)) if (1.0..=12.0).contains(&month) && (2000.0..=2099.0).contains(&year) => {
            Ok((month as i64, year as i64))
        }
        _ => Err(ConnError::text("error.vault.expiryInvalid")),
    }
}

fn contact_fields(value: &Map<String, Value>) -> Result<ContactFields, ConnError> {
    let field = |name: &str| text(value.get(name), name, VAULT_TEXT_LIMIT);
    let fields = ContactFields {
        label: field("label")?,
        full_name: field("fullName")?,
        address: field("address")?,
        address2: field("address2")?,
        city: field("city")?,
        region: field("region")?,
        postal_code: field("postalCode")?,
        country: field("country")?.to_uppercase(),
        phone: field("phone")?,
        email: field("email")?,
    };
    let country_valid = fields.country.is_empty() || (fields.country.len() == 2 && fields.country.bytes().all(|b| b.is_ascii_uppercase()));
    if !country_valid {
        return Err(ConnError::new("country is invalid."));
    }
    if fields.full_name.is_empty() && fields.address.is_empty() && fields.phone.is_empty() && fields.email.is_empty() {
        return Err(ConnError::text("error.vault.contactEmpty"));
    }
    Ok(fields)
}

fn site_list(value: &Value) -> Result<Vec<String>, ConnError> {
    let sites = value.as_array().filter(|sites| sites.len() <= VAULT_FILL_SITE_LIMIT).ok_or_else(|| ConnError::new("fillSites is invalid."))?;
    sites.iter().map(|site| raw_text(Some(site), "fillSites", VAULT_TEXT_LIMIT).map(str::to_owned)).collect()
}

fn vault_two_step_key(value: Option<&Value>) -> Result<Option<String>, ConnError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let key = text(Some(value), "twoStepKey", TWO_STEP_KEY_LIMIT)?;
    if key.is_empty() {
        return Ok(Some(String::new()));
    }
    normalize_two_step_key(&key).map(Some).ok_or_else(|| ConnError::text("error.vault.twoStepKeyInvalid"))
}

fn scope(value: Option<&Value>) -> Result<SaveScope, ConnError> {
    let agents_invalid = || ConnError::new("agents is invalid.");
    match value {
        None => Ok(SaveScope::Absent),
        Some(Value::Null) => Ok(SaveScope::Everyone),
        Some(Value::Array(list)) if list.len() <= VAULT_AGENT_SCOPE_LIMIT => {
            let mut agents: Vec<String> = Vec::new();
            for agent in list {
                let agent = raw_text(Some(agent), "agents", VAULT_AGENT_ID_LIMIT)?;
                if !agents.iter().any(|known| known == agent) {
                    agents.push(agent.to_owned());
                }
            }
            if agents.iter().any(String::is_empty) {
                return Err(agents_invalid());
            }
            if agents.is_empty() {
                return Err(ConnError::text("error.vault.agentsRequired"));
            }
            Ok(SaveScope::Agents(agents))
        }
        Some(_) => Err(agents_invalid()),
    }
}

pub fn decode_save_input(value: &Value) -> Result<SaveInput, ConnError> {
    let object = value.as_object().ok_or_else(|| ConnError::new("Invalid Vault item."))?;
    let item = decode_item(object)?;
    Ok(SaveInput { item, scope: scope(object.get("agents"))? })
}

fn decode_item(value: &Map<String, Value>) -> Result<SaveItem, ConnError> {
    let item_id = id(value.get("id"))?;
    match value.get("kind").and_then(Value::as_str) {
        Some("login") => {
            let website = vault_website(&text(value.get("website"), "website", VAULT_TEXT_LIMIT)?).ok_or_else(|| ConnError::text("error.vault.websiteInvalid"))?;
            let password = match value.get("password") {
                Some(Value::Null) => None,
                other => Some(raw_text(other, "password", VAULT_PASSWORD_LIMIT)?.to_owned()),
            };
            if password.as_deref().is_some_and(|password| js_trim(password).is_empty()) {
                return Err(ConnError::text("error.vault.passwordRequired"));
            }
            let two_step_key = vault_two_step_key(value.get("twoStepKey"))?;
            Ok(SaveItem::Login {
                id: item_id,
                website,
                username: text(value.get("username"), "username", VAULT_TEXT_LIMIT)?,
                notes: text(value.get("notes"), "notes", VAULT_NOTES_LIMIT)?,
                password,
                two_step_key,
            })
        }
        Some("card") => {
            let raw_number = nullable_text(value.get("number"), "number", 32)?;
            let number = raw_number.as_deref().and_then(card_number);
            if raw_number.is_some() && number.is_none() {
                return Err(ConnError::text("error.vault.cardNumberInvalid"));
            }
            let security_code = nullable_text(value.get("securityCode"), "securityCode", 8)?;
            if let Some(code) = security_code.as_deref().filter(|code| !code.is_empty())
                && (!(3..=4).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(ConnError::text("error.vault.securityCodeInvalid"));
            }
            let billing_contact_id = match value.get("billingContactId") {
                Some(Value::Null) => None,
                other => id(other)?,
            };
            let fill_sites = value.get("fillSites").map(site_list).transpose()?;
            let label = text(value.get("label"), "label", VAULT_TEXT_LIMIT)?;
            let name_on_card = text(value.get("nameOnCard"), "nameOnCard", VAULT_TEXT_LIMIT)?;
            let (exp_month, exp_year) = expiry(value.get("expMonth"), value.get("expYear"))?;
            Ok(SaveItem::Card { id: item_id, label, name_on_card, exp_month, exp_year, billing_contact_id, number, security_code, fill_sites })
        }
        Some("contact") => Ok(SaveItem::Contact { id: item_id, fields: contact_fields(value)? }),
        Some("apiKey") => {
            let name = text(value.get("name"), "name", VAULT_TEXT_LIMIT)?;
            if !API_KEY_NAME.is_match(&name) {
                return Err(ConnError::text("error.vault.apiKeyNameInvalid"));
            }
            let key = nullable_text(value.get("key"), "key", VAULT_API_KEY_LIMIT)?;
            if key.as_deref() == Some("") {
                return Err(ConnError::text("error.vault.apiKeyRequired"));
            }
            Ok(SaveItem::ApiKey { id: item_id, name, notes: text(value.get("notes"), "notes", VAULT_NOTES_LIMIT)?, key })
        }
        _ => Err(ConnError::new("Invalid Vault item kind.")),
    }
}

impl SecretRequest {
    /// The decoded request as `decodeVaultSecretRequest` gives it (the body of a remote `reveal`).
    pub fn to_value(&self) -> Value {
        serde_json::json!({ "id": self.id, "field": self.field.name() })
    }
}

impl SaveInput {
    /// The decoded input as `decodeVaultSaveInput` gives it (the body of a remote `save`).
    pub fn to_value(&self) -> Value {
        use serde_json::json;
        let mut out = Map::new();
        let mut put = |key: &str, value: Value| {
            out.insert(key.to_owned(), value);
        };
        match &self.item {
            SaveItem::Login { id, website, username, notes, password, two_step_key } => {
                put("kind", json!("login"));
                put("id", json!(id));
                put("website", json!(website));
                put("username", json!(username));
                put("notes", json!(notes));
                put("password", json!(password));
                if let Some(key) = two_step_key {
                    put("twoStepKey", json!(key));
                }
            }
            SaveItem::Card { id, label, name_on_card, exp_month, exp_year, billing_contact_id, number, security_code, fill_sites } => {
                put("kind", json!("card"));
                put("id", json!(id));
                put("label", json!(label));
                put("nameOnCard", json!(name_on_card));
                put("expMonth", json!(exp_month));
                put("expYear", json!(exp_year));
                put("billingContactId", json!(billing_contact_id));
                put("number", json!(number));
                put("securityCode", json!(security_code));
                if let Some(sites) = fill_sites {
                    put("fillSites", json!(sites));
                }
            }
            SaveItem::Contact { id, fields } => {
                put("kind", json!("contact"));
                put("id", json!(id));
                put("label", json!(fields.label));
                put("fullName", json!(fields.full_name));
                put("address", json!(fields.address));
                put("address2", json!(fields.address2));
                put("city", json!(fields.city));
                put("region", json!(fields.region));
                put("postalCode", json!(fields.postal_code));
                put("country", json!(fields.country));
                put("phone", json!(fields.phone));
                put("email", json!(fields.email));
            }
            SaveItem::ApiKey { id, name, notes, key } => {
                put("kind", json!("apiKey"));
                put("id", json!(id));
                put("name", json!(name));
                put("notes", json!(notes));
                put("key", json!(key));
            }
        }
        match &self.scope {
            SaveScope::Absent => {}
            SaveScope::Everyone => put("agents", Value::Null),
            SaveScope::Agents(agents) => put("agents", json!(agents)),
        }
        Value::Object(out)
    }
}

pub fn decode_secret_request(value: &Value) -> Result<SecretRequest, ConnError> {
    let object = value.as_object().ok_or_else(|| ConnError::new("Invalid Vault secret request."))?;
    let item_id = id(object.get("id"))?.ok_or_else(|| ConnError::new("id is invalid."))?;
    let field = object.get("field").and_then(SecretField::parse).ok_or_else(|| ConnError::new("field is invalid."))?;
    Ok(SecretRequest { id: item_id, field })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(value: Value) -> String {
        decode_save_input(&value).unwrap_err().message
    }

    #[test]
    fn checks_run_in_the_typescript_order() {
        assert_eq!(message(json!([])), "Invalid Vault item.");
        assert_eq!(message(json!({ "kind": "nope" })), "id is invalid.");
        assert_eq!(message(json!({ "kind": "nope", "id": null })), "Invalid Vault item kind.");
        assert_eq!(message(json!({ "kind": "login", "id": null, "website": 3 })), "website must be a string.");
        assert_eq!(message(json!({ "kind": "login", "id": null, "website": "ftp://x" })), crate::text::text("error.vault.websiteInvalid"));
        assert_eq!(
            message(json!({ "kind": "login", "id": null, "website": "a.test", "password": " ", "username": 1 })),
            crate::text::text("error.vault.passwordRequired")
        );
        assert_eq!(
            message(json!({ "kind": "login", "id": null, "website": "a.test", "password": "p", "twoStepKey": "x", "username": 1 })),
            crate::text::text("error.vault.twoStepKeyInvalid")
        );
        assert_eq!(message(json!({ "kind": "login", "id": null, "website": "a.test", "password": "p" })), "username must be a string.");
        assert_eq!(
            message(json!({ "kind": "login", "id": null, "website": "a.test", "password": "p", "username": "", "notes": "", "agents": [] })),
            crate::text::text("error.vault.agentsRequired")
        );
        assert_eq!(
            message(json!({ "kind": "login", "id": null, "website": "a.test", "password": "p", "username": "", "notes": "", "agents": ["a", ""] })),
            "agents is invalid."
        );
        assert_eq!(message(json!({ "kind": "card", "id": null, "number": "4111 1111 1111 1112" })), crate::text::text("error.vault.cardNumberInvalid"));
        assert_eq!(
            message(json!({ "kind": "card", "id": null, "number": "4111-1111-1111-1111", "securityCode": "12" })),
            crate::text::text("error.vault.securityCodeInvalid")
        );
        assert_eq!(
            message(json!({ "kind": "card", "id": null, "number": null, "securityCode": null, "billingContactId": null, "label": "", "nameOnCard": "", "expMonth": 1.5, "expYear": 2030 })),
            crate::text::text("error.vault.expiryInvalid")
        );
        assert_eq!(message(json!({ "kind": "contact", "id": null, "label": "", "fullName": "", "address": "", "address2": "", "city": "", "region": "", "postalCode": "", "country": "usa", "phone": "", "email": "" })), "country is invalid.");
        assert_eq!(message(json!({ "kind": "apiKey", "id": null, "name": "lower" })), crate::text::text("error.vault.apiKeyNameInvalid"));
        assert_eq!(message(json!({ "kind": "apiKey", "id": null, "name": "A", "key": " " })), crate::text::text("error.vault.apiKeyRequired"));
        assert_eq!(message(json!({ "kind": "apiKey", "id": null, "name": "A".repeat(513) })), crate::text::text("error.vault.valueTooLong"));
    }

    #[test]
    fn values_are_trimmed_and_normalized() {
        let input = decode_save_input(&json!({
            "kind": "card", "id": "c1", "number": " 4111-1111 1111-1111 ", "securityCode": "", "billingContactId": null,
            "label": " L ", "nameOnCard": "N", "expMonth": 4.0, "expYear": 2031, "fillSites": [" a "], "agents": ["x", "x", "y"]
        }))
        .unwrap();
        assert_eq!(input.scope, SaveScope::Agents(vec!["x".into(), "y".into()]));
        let SaveItem::Card { number, label, exp_month, fill_sites, security_code, .. } = input.item else { panic!("card") };
        assert_eq!(number.as_deref(), Some("4111111111111111"));
        assert_eq!(label, "L");
        assert_eq!(exp_month, 4);
        assert_eq!(fill_sites, Some(vec![" a ".to_owned()]));
        assert_eq!(security_code.as_deref(), Some(""));
        assert_eq!(vault_website(" https://user@a.test "), None);
        assert_eq!(vault_website(" a.test/x ").as_deref(), Some("a.test/x"));
    }

    #[test]
    fn secret_requests_are_checked() {
        assert_eq!(decode_secret_request(&json!(null)).unwrap_err().message, "Invalid Vault secret request.");
        assert_eq!(decode_secret_request(&json!({ "id": null })).unwrap_err().message, "id is invalid.");
        assert_eq!(decode_secret_request(&json!({ "id": "a", "field": "twoStepKey" })).unwrap_err().message, "field is invalid.");
        assert_eq!(decode_secret_request(&json!({ "id": "a", "field": "key" })).unwrap(), SecretRequest { id: "a".into(), field: SecretField::Key });
    }
}
