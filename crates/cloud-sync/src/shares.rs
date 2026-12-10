use crate::http::{CLIENT_NAME, Fetch, Request, basic_authorization};
use crate::js;
use crate::service::CloudSync;
use crate::store::Record;
use crate::texts;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const MAX_PEOPLE: usize = 20;
const MAX_ID_LENGTH: usize = 255;
const MAX_LABEL_LENGTH: usize = 200;
const READ: i64 = 1;
const UPDATE: i64 = 2;
const PROPERTIES: &str = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:prop><oc:permissions/><oc:owner-id/></d:prop></d:propfind>"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    SignedOut,
    Unauthorized,
    Unreachable,
    Unexpected,
    Refused,
    NotAllowed,
    EditNotAllowed,
    PageMissing,
    PersonMissing,
    AlreadyShared,
    ShareMissing,
    NotChangeable,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Self::SignedOut => texts::SHARE_SIGNED_OUT,
            Self::Unauthorized => texts::SHARE_UNAUTHORIZED,
            Self::Unreachable => texts::SHARE_UNREACHABLE,
            Self::Unexpected => texts::SHARE_UNEXPECTED_ANSWER,
            Self::Refused => texts::SHARE_REFUSED,
            Self::NotAllowed => texts::SHARE_NOT_ALLOWED,
            Self::EditNotAllowed => texts::SHARE_EDIT_NOT_ALLOWED,
            Self::PageMissing => texts::SHARE_PAGE_MISSING,
            Self::PersonMissing => texts::SHARE_PERSON_MISSING,
            Self::AlreadyShared => texts::SHARE_ALREADY_SHARED,
            Self::ShareMissing => texts::SHARE_MISSING,
            Self::NotChangeable => texts::SHARE_NOT_CHANGEABLE,
        }
    }
}

fn status_reason(status: i64, not_found: Reason) -> Option<Reason> {
    if (200..=299).contains(&status) || status == 100 {
        return None;
    }
    Some(match status {
        401 | 997 => Reason::Unauthorized,
        400 | 403 => Reason::Refused,
        404 => not_found,
        429 => Reason::Unreachable,
        status if status >= 500 => Reason::Unreachable,
        _ => Reason::Unexpected,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub id: String,
    pub kind: &'static str,
    pub with_id: String,
    pub label: String,
    pub can_edit: bool,
    pub can_change: bool,
}

impl Share {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "kind": self.kind,
            "withId": self.with_id,
            "label": self.label,
            "canEdit": self.can_edit,
            "canChange": self.can_change,
        })
    }
}

#[derive(Debug, Clone)]
struct Checked {
    share: Share,
    permissions: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub target: &'static str,
    pub id: String,
    pub label: String,
}

impl Person {
    pub fn json(&self) -> Value {
        json!({ "target": self.target, "id": self.id, "label": self.label })
    }
}

#[derive(Debug, Clone)]
struct Access {
    can_share: bool,
    can_edit: bool,
    owner_id: String,
}

fn kind_of(share_type: i64) -> &'static str {
    match share_type {
        0 => "user",
        1 => "group",
        3 => "link",
        4 => "email",
        _ => "other",
    }
}

fn optional_text(row: &serde_json::Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(()),
    }
}

fn optional_bool(row: &serde_json::Map<String, Value>, key: &str) -> Result<Option<bool>, ()> {
    match row.get(key) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(()),
    }
}

fn id_text(value: Option<&Value>) -> Result<String, ()> {
    match value {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(number @ Value::Number(_)) => js::safe_int(number).map(|id| id.to_string()).ok_or(()),
        _ => Err(()),
    }
}

fn int(value: Option<&Value>) -> Result<i64, ()> {
    value.and_then(js::safe_int).ok_or(())
}

static CHANGEABLE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{1,20}$").expect("pattern"));

fn share_of(row: &Value, user_id: &str) -> Result<Checked, ()> {
    let row = row.as_object().ok_or(())?;
    let id = id_text(row.get("id"))?;
    let share_type = int(row.get("share_type"))?;
    let permissions = int(row.get("permissions"))?;
    let uid_owner = row.get("uid_owner").and_then(Value::as_str).ok_or(())?;
    let uid_file_owner = optional_text(row, "uid_file_owner")?;
    let share_with = optional_text(row, "share_with")?;
    let share_with_displayname = optional_text(row, "share_with_displayname")?;
    let label = optional_text(row, "label")?;
    let can_edit = optional_bool(row, "can_edit")?;
    let can_delete = optional_bool(row, "can_delete")?;
    let kind = kind_of(share_type);
    let with_id = if kind == "link" { String::new() } else { share_with.unwrap_or_default() };
    let label = if kind == "link" {
        label.unwrap_or_default()
    } else {
        share_with_displayname.filter(|name| !name.is_empty()).unwrap_or_else(|| with_id.clone())
    };
    let ours = uid_owner == user_id || uid_file_owner.as_deref() == Some(user_id);
    let changeable_kind = kind == "user" || kind == "group";
    let can_change =
        changeable_kind && ours && can_edit != Some(false) && can_delete != Some(false) && CHANGEABLE_ID.is_match(&id);
    Ok(Checked {
        permissions,
        share: Share {
            id,
            kind,
            with_id,
            label: js::slice_units(&label, MAX_LABEL_LENGTH),
            can_edit: (permissions & UPDATE) != 0,
            can_change,
        },
    })
}

fn sharee_of(value: &Value) -> Result<Option<Person>, ()> {
    let sharee = value.as_object().ok_or(())?;
    let label = optional_text(sharee, "label")?;
    let inner = sharee.get("value").and_then(Value::as_object).ok_or(())?;
    let share_type = int(inner.get("shareType"))?;
    let id = id_text(inner.get("shareWith"))?;
    let target = if share_type == 0 { "user" } else { "group" };
    let expected = if target == "user" { 0 } else { 1 };
    if share_type != expected || id.is_empty() || js::length(&id) > MAX_ID_LENGTH {
        return Ok(None);
    }
    let label = label.filter(|label| !label.is_empty()).unwrap_or_else(|| id.clone());
    Ok(Some(Person { target, id, label: js::slice_units(&label, MAX_LABEL_LENGTH) }))
}

fn sharee_list(value: &serde_json::Map<String, Value>, key: &str) -> Result<Vec<Value>, ()> {
    match value.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(_) => Err(()),
    }
}

fn people_of(data: &Value) -> Result<Vec<Person>, ()> {
    let data = data.as_object().ok_or(())?;
    let users = sharee_list(data, "users")?;
    let groups = sharee_list(data, "groups")?;
    let (exact_users, exact_groups) = match data.get("exact") {
        None => (Vec::new(), Vec::new()),
        Some(Value::Object(exact)) => (sharee_list(exact, "users")?, sharee_list(exact, "groups")?),
        Some(_) => return Err(()),
    };
    let mut decoded = Vec::new();
    for list in [&users, &groups, &exact_users, &exact_groups] {
        let mut people = Vec::new();
        for item in list {
            people.push(sharee_of(item)?);
        }
        decoded.push(people);
    }
    let order = [2, 3, 0, 1];
    Ok(order.iter().flat_map(|index| decoded[*index].clone()).flatten().collect())
}

static PERMISSIONS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"<(?:[A-Za-z0-9_.-]+:)?permissions(?:{}[^>]*)?>([A-Za-z]*)</", JS_SPACE)).expect("pattern"));
static OWNER_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"<(?:[A-Za-z0-9_.-]+:)?owner-id(?:{}[^>]*)?>([^<]*)</", JS_SPACE)).expect("pattern"));
const JS_SPACE: &str = r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

fn decode_xml_text(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

fn access_of(xml: &str) -> Option<Access> {
    let permissions = PERMISSIONS.captures(xml)?.get(1)?.as_str().to_owned();
    let owner_id = OWNER_ID.captures(xml)?.get(1)?.as_str().to_owned();
    Some(Access { can_share: permissions.contains('R'), can_edit: permissions.contains('W'), owner_id: decode_xml_text(&owner_id) })
}

struct OcsRequest {
    method: &'static str,
    path: String,
    query: Vec<(String, String)>,
    form: Option<Vec<(String, String)>>,
    not_found: Reason,
}

pub struct Shares {
    cloud_sync: Arc<CloudSync>,
    fetch: Arc<dyn Fetch>,
    changes: tokio::sync::Mutex<()>,
}

fn pairs(list: &[(String, String)]) -> String {
    let borrowed: Vec<(&str, &str)> = list.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    js::form_encode(&borrowed)
}

impl Shares {
    pub fn new(cloud_sync: Arc<CloudSync>) -> Self {
        let fetch = cloud_sync.fetch();
        Self { cloud_sync, fetch, changes: tokio::sync::Mutex::new(()) }
    }

    fn record(&self) -> Result<Arc<Record>, Reason> {
        self.cloud_sync.record().ok_or(Reason::SignedOut)
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Share>, Reason> {
        let record = self.record()?;
        let shares = self.shares(&record, path).await?;
        if shares.is_empty() {
            let access = self.access(&record, path).await?;
            if !access.can_share {
                return Err(Reason::NotAllowed);
            }
        }
        Ok(shares.into_iter().map(|checked| checked.share).collect())
    }

    pub async fn people(&self, path: &str, query: &str) -> Result<Vec<Person>, Reason> {
        let record = self.record()?;
        let (access, shares, found) =
            tokio::try_join!(self.access(&record, path), self.shares(&record, path), self.search(&record, query))?;
        if !access.can_share {
            return Err(Reason::NotAllowed);
        }
        let mut hidden: std::collections::HashSet<String> =
            [format!("user:{}", record.user_id), format!("user:{}", access.owner_id)].into_iter().collect();
        for checked in &shares {
            hidden.insert(format!("{}:{}", checked.share.kind, checked.share.with_id));
        }
        let mut people = Vec::new();
        for person in found {
            if hidden.insert(format!("{}:{}", person.target, person.id)) {
                people.push(person);
            }
        }
        people.truncate(MAX_PEOPLE);
        Ok(people)
    }

    pub async fn add(&self, path: &str, target: &str, id: &str, can_edit: bool) -> Result<Vec<Share>, Reason> {
        let _turn = self.changes.lock().await;
        let record = self.record()?;
        let (access, shares) = tokio::try_join!(self.access(&record, path), self.shares(&record, path))?;
        if !access.can_share {
            return Err(Reason::NotAllowed);
        }
        if can_edit && !access.can_edit {
            return Err(Reason::EditNotAllowed);
        }
        let has_access = target == "user" && (id == record.user_id || id == access.owner_id);
        if has_access || shares.iter().any(|checked| checked.share.kind == target && checked.share.with_id == id) {
            return Err(Reason::AlreadyShared);
        }
        let share_type = if target == "user" { "0" } else { "1" };
        let permissions = if can_edit { READ | UPDATE } else { READ };
        self.ocs(
            &record,
            OcsRequest {
                method: "POST",
                path: "/shares".into(),
                query: Vec::new(),
                form: Some(vec![
                    ("path".into(), path.into()),
                    ("shareType".into(), share_type.into()),
                    ("shareWith".into(), id.into()),
                    ("permissions".into(), permissions.to_string()),
                ]),
                not_found: Reason::PersonMissing,
            },
        )
        .await?;
        self.current_shares(&record, path).await
    }

    pub async fn change(&self, path: &str, share_id: &str, can_edit: bool) -> Result<Vec<Share>, Reason> {
        let _turn = self.changes.lock().await;
        let record = self.record()?;
        let current = self.changeable(&record, path, share_id).await?;
        if can_edit && !current.share.can_edit {
            let access = self.access(&record, path).await?;
            if !access.can_edit {
                return Err(Reason::EditNotAllowed);
            }
        }
        if can_edit != current.share.can_edit {
            let permissions = if can_edit { current.permissions | UPDATE } else { current.permissions & !UPDATE };
            self.ocs(
                &record,
                OcsRequest {
                    method: "PUT",
                    path: format!("/shares/{share_id}"),
                    query: Vec::new(),
                    form: Some(vec![("permissions".into(), permissions.to_string())]),
                    not_found: Reason::ShareMissing,
                },
            )
            .await?;
        }
        self.current_shares(&record, path).await
    }

    pub async fn remove(&self, path: &str, share_id: &str) -> Result<Vec<Share>, Reason> {
        let _turn = self.changes.lock().await;
        let record = self.record()?;
        self.changeable(&record, path, share_id).await?;
        self.ocs(
            &record,
            OcsRequest {
                method: "DELETE",
                path: format!("/shares/{share_id}"),
                query: Vec::new(),
                form: None,
                not_found: Reason::ShareMissing,
            },
        )
        .await?;
        self.current_shares(&record, path).await
    }

    async fn changeable(&self, record: &Arc<Record>, path: &str, share_id: &str) -> Result<Checked, Reason> {
        let shares = self.shares(record, path).await?;
        let current = shares.into_iter().find(|checked| checked.share.id == share_id).ok_or(Reason::ShareMissing)?;
        if !current.share.can_change {
            return Err(Reason::NotChangeable);
        }
        Ok(current)
    }

    async fn current_shares(&self, record: &Arc<Record>, path: &str) -> Result<Vec<Share>, Reason> {
        Ok(self.shares(record, path).await?.into_iter().map(|checked| checked.share).collect())
    }

    async fn shares(&self, record: &Arc<Record>, path: &str) -> Result<Vec<Checked>, Reason> {
        let data = self
            .ocs(
                record,
                OcsRequest {
                    method: "GET",
                    path: "/shares".into(),
                    query: vec![("path".into(), path.into()), ("reshares".into(), "true".into())],
                    form: None,
                    not_found: Reason::PageMissing,
                },
            )
            .await?;
        let rows = data.as_array().ok_or(Reason::Unexpected)?;
        let mut checked = Vec::new();
        for row in rows {
            checked.push(share_of(row, &record.user_id).map_err(|()| Reason::Unexpected)?);
        }
        Ok(checked)
    }

    async fn search(&self, record: &Arc<Record>, search: &str) -> Result<Vec<Person>, Reason> {
        let query = vec![
            ("search".into(), search.into()),
            ("itemType".into(), "file".into()),
            ("perPage".into(), "50".into()),
            ("lookup".into(), "false".into()),
            ("shareType[]".into(), "0".into()),
            ("shareType[]".into(), "1".into()),
        ];
        let data = self
            .ocs(record, OcsRequest { method: "GET", path: "/sharees".into(), query, form: None, not_found: Reason::PageMissing })
            .await?;
        people_of(&data).map_err(|()| Reason::Unexpected)
    }

    async fn access(&self, record: &Arc<Record>, path: &str) -> Result<Access, Reason> {
        let file = path.split('/').map(js::encode_uri_component).collect::<Vec<_>>().join("/");
        let url = format!("{}/remote.php/dav/files/{}{}", record.server_url, js::encode_uri_component(&record.user_id), file);
        let request = Request::new("PROPFIND", url)
            .header("Depth", "0")
            .header("Content-Type", "application/xml")
            .body(PROPERTIES.as_bytes().to_vec());
        let (status, text) = self.send(record, request).await?;
        if let Some(reason) = status_reason(i64::from(status), Reason::PageMissing) {
            return Err(reason);
        }
        access_of(&text).ok_or(Reason::Unexpected)
    }

    async fn ocs(&self, record: &Arc<Record>, request: OcsRequest) -> Result<Value, Reason> {
        let mut query = request.query.clone();
        match query.iter_mut().find(|(name, _)| name == "format") {
            Some(entry) => entry.1 = "json".into(),
            None => query.push(("format".into(), "json".into())),
        }
        let url = format!("{}/ocs/v2.php/apps/files_sharing/api/v1{}?{}", record.server_url, request.path, pairs(&query));
        let mut http = Request::new(request.method, url).header("Accept", "application/json").header("OCS-APIRequest", "true");
        if let Some(form) = &request.form {
            http = http.header("Content-Type", "application/x-www-form-urlencoded").body(pairs(form));
        }
        let (status, text) = self.send(record, http).await?;
        if let Some(reason) = status_reason(i64::from(status), request.not_found) {
            return Err(reason);
        }
        let parsed: Value = serde_json::from_str(&text).map_err(|_| Reason::Unexpected)?;
        let ocs = parsed.get("ocs").filter(|ocs| ocs.is_object()).ok_or(Reason::Unexpected)?;
        let meta = ocs.get("meta").filter(|meta| meta.is_object()).ok_or(Reason::Unexpected)?;
        let code = meta.get("statuscode").and_then(js::safe_int).ok_or(Reason::Unexpected)?;
        let data = ocs.get("data").cloned().ok_or(Reason::Unexpected)?;
        if !parsed.is_object() {
            return Err(Reason::Unexpected);
        }
        let reason = status_reason(code, request.not_found);
        if reason == Some(Reason::Unauthorized) {
            self.cloud_sync.report_unauthorized(Some(record));
        }
        match reason {
            Some(reason) => Err(reason),
            None => Ok(data),
        }
    }

    async fn send(&self, record: &Arc<Record>, request: Request) -> Result<(u16, String), Reason> {
        let mut request = request;
        let extra = std::mem::take(&mut request.headers);
        request = request.header("User-Agent", CLIENT_NAME);
        for (name, value) in extra {
            request = request.header(&name, value);
        }
        request = request.header("Authorization", basic_authorization(&record.login_name, &record.app_password));
        let fetch = Arc::clone(&self.fetch);
        let answer = tokio::time::timeout(REQUEST_TIMEOUT, async move {
            let mut response = fetch.fetch(request).await?;
            let status = response.status;
            let mut bytes = Vec::new();
            use futures_util::StreamExt;
            while let Some(chunk) = response.body.next().await {
                bytes.extend_from_slice(&chunk?);
                if bytes.len() > MAX_ANSWER_BYTES {
                    return Ok::<_, String>((status, None));
                }
            }
            Ok((status, Some(crate::http::utf8_text(&bytes))))
        })
        .await;
        let (status, text) = match answer {
            Ok(Ok(answer)) => answer,
            _ => return Err(Reason::Unreachable),
        };
        if status == 401 {
            self.cloud_sync.report_unauthorized(Some(record));
            return Err(Reason::Unauthorized);
        }
        text.map(|text| (status, text)).ok_or(Reason::Unexpected)
    }
}

pub fn shares_json(shares: &[Share]) -> Value {
    Value::Array(shares.iter().map(Share::json).collect())
}

pub fn people_json(people: &[Person]) -> Value {
    Value::Array(people.iter().map(Person::json).collect())
}
