//! The CRM contract (packages/contracts/src/ipc-crm.ts): the limits, the fixed lists and the input checks.
use serde_json::{Map, Value};

use crate::js::{
    MAX_SAFE_INTEGER, date_parse, has_only, integer_in_range, is_bounded_string, is_identifier, is_null, is_one_of,
    is_undefined, js_len, js_trim,
};

pub const LIMIT_NAME: usize = 200;
pub const LIMIT_TEXT: usize = 500;
pub const LIMIT_NOTES: usize = 4_000;
pub const LIMIT_LABEL: usize = 80;
pub const LIMIT_TAG: usize = 40;
pub const LIMIT_STATUSES: i64 = 50;
pub const LIMIT_TAGS: i64 = 500;
pub const LIMIT_CUSTOMER_TAGS: usize = 50;
pub const LIMIT_CUSTOMER_PLANS: i64 = 50;
pub const LIMIT_AGENTS: usize = 500;
pub const LIMIT_PAGE: usize = 500;
pub const LIMIT_PAYMENT_IDS: usize = 500;
pub const LIMIT_SPLIT_PARTS: usize = 24;
pub const LIMIT_PENDING_PROPOSALS: i64 = 500;
pub const LIMIT_AMOUNT_MINOR: f64 = 1_000_000_000_000.0;

pub const BUILTIN_STATUS_IDS: [&str; 3] = ["lead", "customer", "former"];
pub const TONES: [&str; 6] = ["info-light", "secondary", "outline", "warning-light", "success-light", "primary-light"];
pub const METHODS: [&str; 5] = ["stripe", "transfer", "crypto", "paypal", "cash"];
pub const EVERY: [&str; 4] = ["month", "quarter", "year", "once"];
pub const SOURCE_KINDS: [&str; 1] = ["stripe"];
pub const SOURCE_STATES: [&str; 3] = ["syncing", "ok", "error"];
pub const SOURCE_ERRORS: [&str; 5] = ["invalid-key", "permission", "rate-limited", "network", "stripe"];
pub const ACTOR_KINDS: [&str; 3] = ["person", "agent", "source"];
pub const PAYMENT_STATES: [&str; 2] = ["open", "paid"];

/// `CRM_TEXT_FIELDS` with their columns (`CRM_TEXT_COLUMNS` of crm-store.ts).
pub const TEXT_FIELDS: [(&str, &str); 10] = [
    ("name", "name"),
    ("contactName", "contact_name"),
    ("contactEmail", "contact_email"),
    ("phone", "phone"),
    ("billingEmail", "billing_email"),
    ("domain", "domain"),
    ("taxId", "tax_id"),
    ("address", "address"),
    ("stripeCustomerId", "stripe_customer_id"),
    ("notes", "notes"),
];

/// `CRM_PRIVATE_FIELDS`.
pub const PRIVATE_FIELDS: [&str; 17] = [
    "name",
    "contactName",
    "contactEmail",
    "phone",
    "billingEmail",
    "domain",
    "taxId",
    "address",
    "stripeCustomerId",
    "notes",
    "amounts",
    "dates",
    "status",
    "tags",
    "plans",
    "method",
    "owner",
];

pub const PROPOSED_KINDS: [&str; 10] = [
    "customer-create",
    "customer-update",
    "customer-tags",
    "plan-create",
    "plan-update",
    "plan-end",
    "payment-create",
    "payment-update",
    "payment-paid",
    "payment-split",
];

fn text_names() -> Vec<&'static str> {
    TEXT_FIELDS.iter().map(|(field, _)| *field).collect()
}

/// `isCrmDate`.
pub fn is_crm_date(value: Option<&Value>) -> bool {
    let Some(text) = value.and_then(Value::as_str) else { return false };
    let bytes = text.as_bytes();
    let shape = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes.iter().enumerate().all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
    if !shape {
        return false;
    }
    let year: i64 = text[..4].parse().unwrap_or(-1);
    let month: i64 = text[5..7].parse().unwrap_or(0);
    let day: i64 = text[8..10].parse().unwrap_or(0);
    // `new Date("YYYY-MM-DDT00:00:00Z")` is NaN for a month or day out of range; the ISO text of the date must give
    // the same text back (no 2026-02-30).
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    let days = codebot_workflows::schedule::days_from_civil(year, month, day);
    codebot_workflows::schedule::civil_from_days(days) == (year, month, day)
}

/// `isCrmTimestamp`.
pub fn is_crm_timestamp(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| js_len(text) <= 64 && date_parse(text).is_some())
}

/// `isCrmCurrency`.
pub fn is_crm_currency(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| text.len() == 3 && text.bytes().all(|b| b.is_ascii_uppercase()))
}

/// `isCrmAmount`.
pub fn is_crm_amount(value: Option<&Value>) -> bool {
    integer_in_range(value, 0.0, LIMIT_AMOUNT_MINOR)
}

/// `isLabel`.
fn is_label(value: Option<&Value>, maximum: usize) -> bool {
    is_bounded_string(value, maximum)
        && value.and_then(Value::as_str).is_some_and(|text| {
            let trimmed = js_trim(text);
            !trimmed.is_empty() && trimmed == text
        })
}

fn is_text(field: &str, value: Option<&Value>) -> bool {
    if field == "name" {
        return is_label(value, LIMIT_NAME);
    }
    is_bounded_string(value, if field == "notes" { LIMIT_NOTES } else { LIMIT_TEXT })
}

fn is_id_list(value: Option<&Value>, maximum: usize) -> bool {
    let Some(items) = value.and_then(Value::as_array) else { return false };
    if items.len() > maximum || !items.iter().all(|item| is_identifier(Some(item))) {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    items.iter().all(|item| seen.insert(item.as_str().unwrap_or_default()))
}

fn is_nullable(value: Option<&Value>, guard: impl Fn(Option<&Value>) -> bool) -> bool {
    is_null(value) || guard(value)
}

fn is_method(value: Option<&Value>) -> bool {
    is_one_of(&METHODS, value)
}

fn customer_keys(with_tags: bool) -> Vec<&'static str> {
    let mut keys = text_names();
    keys.extend(["statusId", "ownerAgentId", "method", "currency"]);
    if with_tags {
        keys.push("tagIds");
    }
    keys
}

fn is_customer_fields(value: &Map<String, Value>) -> bool {
    TEXT_FIELDS.iter().all(|(field, _)| is_undefined(value.get(*field)) || is_text(field, value.get(*field)))
        && (is_undefined(value.get("statusId")) || is_identifier(value.get("statusId")))
        && (is_undefined(value.get("ownerAgentId")) || is_nullable(value.get("ownerAgentId"), is_identifier))
        && (is_undefined(value.get("method")) || is_nullable(value.get("method"), is_method))
        && (is_undefined(value.get("currency")) || is_crm_currency(value.get("currency")))
}

fn is_customer_input(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    has_only(value, &customer_keys(true))
        && is_text("name", value.get("name"))
        && is_crm_currency(value.get("currency"))
        && is_customer_fields(value)
        && (is_undefined(value.get("tagIds")) || is_id_list(value.get("tagIds"), LIMIT_CUSTOMER_TAGS))
}

fn is_customer_patch(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    !value.is_empty() && has_only(value, &customer_keys(false)) && is_customer_fields(value)
}

fn is_plan_input(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    has_only(value, &["customerId", "name", "amountMinor", "every", "startsOn"])
        && is_identifier(value.get("customerId"))
        && is_label(value.get("name"), LIMIT_LABEL)
        && is_crm_amount(value.get("amountMinor"))
        && is_one_of(&EVERY, value.get("every"))
        && is_crm_date(value.get("startsOn"))
}

fn is_plan_patch(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    !value.is_empty()
        && has_only(value, &["name", "amountMinor", "every"])
        && (is_undefined(value.get("name")) || is_label(value.get("name"), LIMIT_LABEL))
        && (is_undefined(value.get("amountMinor")) || is_crm_amount(value.get("amountMinor")))
        && (is_undefined(value.get("every")) || is_one_of(&EVERY, value.get("every")))
}

fn is_payment_input(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    has_only(value, &["customerId", "label", "amountMinor", "dueOn", "method", "paidAt"])
        && is_identifier(value.get("customerId"))
        && is_label(value.get("label"), LIMIT_LABEL)
        && is_crm_amount(value.get("amountMinor"))
        && is_crm_date(value.get("dueOn"))
        && (is_undefined(value.get("method")) || is_nullable(value.get("method"), is_method))
        && (is_undefined(value.get("paidAt")) || is_nullable(value.get("paidAt"), is_crm_timestamp))
}

fn is_payment_patch(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_object) else { return false };
    !value.is_empty()
        && has_only(value, &["label", "amountMinor", "dueOn", "method"])
        && (is_undefined(value.get("label")) || is_label(value.get("label"), LIMIT_LABEL))
        && (is_undefined(value.get("amountMinor")) || is_crm_amount(value.get("amountMinor")))
        && (is_undefined(value.get("dueOn")) || is_crm_date(value.get("dueOn")))
        && (is_undefined(value.get("method")) || is_nullable(value.get("method"), is_method))
}

fn is_split_parts(value: Option<&Value>) -> bool {
    let Some(parts) = value.and_then(Value::as_array) else { return false };
    parts.len() >= 2
        && parts.len() <= LIMIT_SPLIT_PARTS
        && parts.iter().all(|part| {
            part.as_object().is_some_and(|part| {
                has_only(part, &["amountMinor", "dueOn"])
                    && is_crm_amount(part.get("amountMinor"))
                    && part.get("amountMinor").and_then(Value::as_f64).is_some_and(|amount| amount > 0.0)
                    && is_crm_date(part.get("dueOn"))
            })
        })
}

fn is_proposed_fields(value: &Map<String, Value>) -> bool {
    match value.get("kind").and_then(Value::as_str) {
        Some("customer-create") => has_only(value, &["kind", "customer"]) && is_customer_input(value.get("customer")),
        Some("customer-update") => {
            has_only(value, &["kind", "customerId", "patch"])
                && is_identifier(value.get("customerId"))
                && is_customer_patch(value.get("patch"))
        }
        Some("customer-tags") => {
            has_only(value, &["kind", "customerId", "tagIds"])
                && is_identifier(value.get("customerId"))
                && is_id_list(value.get("tagIds"), LIMIT_CUSTOMER_TAGS)
        }
        Some("plan-create") => has_only(value, &["kind", "plan"]) && is_plan_input(value.get("plan")),
        Some("plan-update") => {
            has_only(value, &["kind", "planId", "patch"])
                && is_identifier(value.get("planId"))
                && is_plan_patch(value.get("patch"))
        }
        Some("plan-end") => {
            has_only(value, &["kind", "planId", "endsOn"])
                && is_identifier(value.get("planId"))
                && is_crm_date(value.get("endsOn"))
        }
        Some("payment-create") => has_only(value, &["kind", "payment"]) && is_payment_input(value.get("payment")),
        Some("payment-update") => {
            has_only(value, &["kind", "paymentId", "patch"])
                && is_identifier(value.get("paymentId"))
                && is_payment_patch(value.get("patch"))
        }
        Some("payment-paid") => {
            has_only(value, &["kind", "paymentIds", "paidAt"])
                && is_id_list(value.get("paymentIds"), LIMIT_PAYMENT_IDS)
                && value.get("paymentIds").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty())
                && is_nullable(value.get("paidAt"), is_crm_timestamp)
        }
        Some("payment-split") => {
            has_only(value, &["kind", "paymentId", "parts"])
                && is_identifier(value.get("paymentId"))
                && is_split_parts(value.get("parts"))
        }
        _ => false,
    }
}

/// `isCrmProposedChange`.
pub fn is_crm_proposed_change(value: &Value) -> bool {
    value.as_object().is_some_and(|value| is_one_of(&PROPOSED_KINDS, value.get("kind")) && is_proposed_fields(value))
}

/// `isCrmChange`.
pub fn is_crm_change(value: &Value) -> bool {
    let Some(value) = value.as_object() else { return false };
    let Some(kind) = value.get("kind").and_then(Value::as_str) else { return false };
    match kind {
        "customer-update" => {
            has_only(value, &["kind", "customerId", "patch", "baseRevision"])
                && is_identifier(value.get("customerId"))
                && is_customer_patch(value.get("patch"))
                && integer_in_range(value.get("baseRevision"), 1.0, MAX_SAFE_INTEGER)
        }
        "customer-delete" => has_only(value, &["kind", "customerId"]) && is_identifier(value.get("customerId")),
        "tag-create" => has_only(value, &["kind", "label"]) && is_label(value.get("label"), LIMIT_TAG),
        "tag-delete" => has_only(value, &["kind", "tagId"]) && is_identifier(value.get("tagId")),
        "status-create" => has_only(value, &["kind", "label"]) && is_label(value.get("label"), LIMIT_LABEL),
        "status-rename" => {
            has_only(value, &["kind", "statusId", "label"])
                && is_identifier(value.get("statusId"))
                && is_label(value.get("label"), LIMIT_LABEL)
        }
        "status-delete" => {
            has_only(value, &["kind", "statusId", "replaceWith"])
                && is_identifier(value.get("statusId"))
                && is_identifier(value.get("replaceWith"))
                && value.get("statusId") != value.get("replaceWith")
        }
        "plan-delete" => has_only(value, &["kind", "planId"]) && is_identifier(value.get("planId")),
        "payment-delete" => has_only(value, &["kind", "paymentId"]) && is_identifier(value.get("paymentId")),
        "private-fields" => {
            has_only(value, &["kind", "fields"])
                && value.get("fields").and_then(Value::as_array).is_some_and(|fields| {
                    let mut seen = std::collections::HashSet::new();
                    fields.iter().all(|field| is_one_of(&PRIVATE_FIELDS, Some(field)))
                        && fields.iter().all(|field| seen.insert(field.as_str().unwrap_or_default()))
                })
        }
        "agent-access" => has_only(value, &["kind", "agentIds"]) && is_id_list(value.get("agentIds"), LIMIT_AGENTS),
        "proposal-decide" => {
            has_only(value, &["kind", "proposalId", "approve"])
                && is_identifier(value.get("proposalId"))
                && value.get("approve").is_some_and(Value::is_boolean)
        }
        _ => is_one_of(&PROPOSED_KINDS, value.get("kind")) && is_proposed_fields(value),
    }
}

/// `isCursor`.
fn is_cursor(value: Option<&Value>) -> bool {
    is_bounded_string(value, 128) && value.and_then(Value::as_str).is_some_and(|text| !text.is_empty())
}

/// `isCrmCustomerPageInput`.
pub fn is_customer_page_input(value: &Value) -> bool {
    value.as_object().is_some_and(|value| {
        has_only(value, &["after"])
            && (is_undefined(value.get("after")) || integer_in_range(value.get("after"), 1.0, MAX_SAFE_INTEGER))
    })
}

/// `isCrmPaymentPageInput`.
pub fn is_payment_page_input(value: &Value) -> bool {
    value.as_object().is_some_and(|value| {
        has_only(value, &["state", "customerId", "after"])
            && is_one_of(&PAYMENT_STATES, value.get("state"))
            && (is_undefined(value.get("customerId")) || is_identifier(value.get("customerId")))
            && (is_undefined(value.get("after")) || is_cursor(value.get("after")))
    })
}

/// `isCrmActivityPageInput`.
pub fn is_activity_page_input(value: &Value) -> bool {
    value.as_object().is_some_and(|value| {
        has_only(value, &["customerId", "after"])
            && is_identifier(value.get("customerId"))
            && (is_undefined(value.get("after")) || is_cursor(value.get("after")))
    })
}

/// `isCrmSourceConnectInput`.
pub fn is_source_connect_input(value: &Value) -> bool {
    value.as_object().is_some_and(|value| {
        has_only(value, &["kind", "key"])
            && is_one_of(&SOURCE_KINDS, value.get("kind"))
            && is_bounded_string(value.get("key"), 255)
            && value.get("key").and_then(Value::as_str).is_some_and(|key| !key.is_empty())
    })
}

/// `isCrmSourceInput`.
pub fn is_source_input(value: &Value) -> bool {
    value.as_object().is_some_and(|value| has_only(value, &["sourceId"]) && is_identifier(value.get("sourceId")))
}

/// `isCrmSettings`.
pub fn is_settings(value: &Value) -> bool {
    value.as_object().is_some_and(|value| has_only(value, &["enabled"]) && value.get("enabled").is_some_and(Value::is_boolean))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dates_and_changes_follow_the_contract() {
        assert!(is_crm_date(Some(&json!("2026-02-28"))));
        assert!(is_crm_date(Some(&json!("2024-02-29"))));
        assert!(!is_crm_date(Some(&json!("2026-02-29"))));
        assert!(!is_crm_date(Some(&json!("2026-13-01"))));
        assert!(!is_crm_date(Some(&json!("26-01-01"))));
        assert!(is_crm_timestamp(Some(&json!("2026-01-02T03:04:05.000Z"))));
        assert!(!is_crm_timestamp(Some(&json!("tomorrow"))));
        assert!(is_crm_change(&json!({"kind": "tag-create", "label": "VIP"})));
        assert!(!is_crm_change(&json!({"kind": "tag-create", "label": " VIP"})));
        assert!(!is_crm_change(&json!({"kind": "status-delete", "statusId": "a", "replaceWith": "a"})));
        assert!(is_crm_change(&json!({"kind": "customer-create", "customer": {"name": "Acme", "currency": "USD"}})));
        assert!(!is_crm_change(&json!({"kind": "customer-create", "customer": {"name": "Acme", "currency": "usd"}})));
        assert!(!is_crm_change(&json!({"kind": "customer-update", "customerId": "c", "patch": {"name": "A"}})));
        assert!(is_crm_proposed_change(&json!({"kind": "customer-update", "customerId": "c", "patch": {"name": "A"}})));
        assert!(!is_crm_change(&json!({"kind": "payment-split", "paymentId": "p", "parts": [{"amountMinor": 0, "dueOn": "2026-01-01"}, {"amountMinor": 1, "dueOn": "2026-01-01"}]})));
    }
}
