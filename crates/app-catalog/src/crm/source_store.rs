//! The rows that a payment source (Stripe) keeps in the CRM (src/backend/crm/crm-source-store.ts): connect and
//! disconnect, the sync state, and one batch of source rows at a time (`SourceSync`).
use std::collections::HashMap;

use rusqlite::types::Value as SqlValue;
use serde_json::{Value, json};

use super::contract::{LIMIT_CUSTOMER_PLANS, LIMIT_LABEL, LIMIT_NAME, LIMIT_TEXT};
use super::store::{
    Actor, CrmResult, NewCustomer, NewPayment, Source, Store, Write, refused,
};
use crate::js::{js_slice_to, js_trim, number_value, stringify};
use crate::sql::{self, Row, int, num, opt_text, optional_string, required_string, text};
use crate::text::crm as texts;

/// `SourceCustomer`.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceCustomer {
    pub reference: String,
    pub external_id: String,
    pub name: String,
    pub email: String,
    pub phone: String,
    pub currency: String,
}

/// `SourcePlan`.
#[derive(Debug, Clone, PartialEq)]
pub struct SourcePlan {
    pub reference: String,
    pub customer: SourceCustomer,
    pub name: String,
    pub amount_minor: f64,
    pub currency: String,
    pub every: Option<&'static str>,
    pub starts_on: String,
    pub ends_on: Option<String>,
}

/// `SourcePayment`.
#[derive(Debug, Clone, PartialEq)]
pub struct SourcePayment {
    pub reference: String,
    pub customer: SourceCustomer,
    pub plan_ref: Option<String>,
    pub label: String,
    pub amount_minor: f64,
    pub currency: String,
    pub due_on: String,
    pub paid_at: Option<String>,
    pub removed: bool,
}

/// `SourceBatch`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceBatch {
    pub customers: Vec<SourceCustomer>,
    pub plans: Vec<SourcePlan>,
    pub payments: Vec<SourcePayment>,
}

/// `SourceSkips`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Skips {
    pub currency: u64,
    pub interval: u64,
    pub limit: u64,
}

impl Skips {
    pub fn json(&self) -> Value {
        json!({ "currency": self.currency, "interval": self.interval, "limit": self.limit })
    }
}

/// `SourceStatePatch`.
pub struct StatePatch<'p> {
    pub state: &'p str,
    pub error_code: Option<&'p str>,
    pub synced_at: Option<String>,
    pub skipped: Option<Skips>,
}

const TABLES: [&str; 3] = ["crm_customers", "crm_plans", "crm_payments"];

/// `cut(value, limit)`.
fn cut(value: &str, limit: usize) -> String {
    js_trim(js_slice_to(js_trim(value), limit)).to_owned()
}

/// `CrmSourceStore`.
pub struct SourceStore<'s, 'a> {
    store: &'s Store<'a>,
}

impl<'s, 'a> SourceStore<'s, 'a> {
    pub fn new(store: &'s Store<'a>) -> Self {
        Self { store }
    }

    /// `insert(input)`.
    pub fn insert(&self, kind: &str, test_mode: bool, account_label: &str, key_hint: &str) -> CrmResult<Source> {
        let db = self.store.db;
        self.store.transaction(|| {
            if sql::get(db, "SELECT 1 AS found FROM crm_sources WHERE kind = ?", &[text(kind)])?.is_some() {
                return refused(texts::SOURCE_CONNECTED);
            }
            let source_id = self.store.new_id();
            sql::run(
                db,
                "INSERT INTO crm_sources (source_id, kind, test_mode, account_label, key_hint, state, connected_at)
           VALUES (?, ?, ?, ?, ?, 'syncing', ?)",
                &[
                    text(&source_id),
                    text(kind),
                    int(i64::from(test_mode)),
                    text(cut(account_label, 200)),
                    text(key_hint),
                    text(self.store.timestamp()),
                ],
            )?;
            for table in TABLES {
                sql::run(
                    db,
                    &format!("UPDATE {table} SET source_id = ? WHERE source_id IS NULL AND source_ref LIKE ? ESCAPE '\\'"),
                    &[text(&source_id), text(format!("{kind}:%"))],
                )?;
            }
            self.store.source(&source_id)
        })
    }

    /// `delete(sourceId)`.
    pub fn delete(&self, source_id: &str) -> CrmResult<Source> {
        let db = self.store.db;
        self.store.transaction(|| {
            let source = self.store.source(source_id)?;
            for table in TABLES {
                sql::run(db, &format!("UPDATE {table} SET source_id = NULL WHERE source_id = ?"), &[text(source_id)])?;
            }
            sql::run(db, "DELETE FROM crm_sources WHERE source_id = ?", &[text(source_id)])?;
            Ok(source)
        })
    }

    /// `setState(sourceId, patch)`: false when the source is gone.
    pub fn set_state(&self, source_id: &str, patch: StatePatch<'_>) -> CrmResult<bool> {
        let mut sets = vec!["state = ?", "error_code = ?"];
        let mut values = vec![text(patch.state), opt_text(patch.error_code)];
        if let Some(synced_at) = patch.synced_at {
            sets.push("synced_at = ?");
            values.push(text(synced_at));
        }
        if let Some(skipped) = patch.skipped {
            sets.push("skipped_json = ?");
            values.push(text(stringify(&skipped.json())));
        }
        values.push(text(source_id));
        let changed =
            sql::run(self.store.db, &format!("UPDATE crm_sources SET {} WHERE source_id = ?", sets.join(", ")), &values)?;
        Ok(changed > 0)
    }

    /// `openRefs(sourceId)`.
    pub fn open_refs(&self, source_id: &str) -> CrmResult<Vec<String>> {
        sql::all(
            self.store.db,
            "SELECT source_ref FROM crm_plans WHERE source_id = ?1 AND (ends_on IS NULL OR ends_on >= ?2)
           UNION ALL SELECT source_ref FROM crm_payments WHERE source_id = ?1 AND paid_at IS NULL",
            &[text(source_id), text(self.store.today())],
        )?
        .iter()
        .map(|row| required_string(row, "source_ref"))
        .collect()
    }

    /// `apply(sourceId, batch, skips)`: whether a row changed.
    pub fn apply(&self, source_id: &str, batch: &SourceBatch, skips: &mut Skips) -> CrmResult<bool> {
        self.store.transaction(|| {
            let source = self.store.source(source_id)?;
            let mut sync = SourceSync::new(self.store, &source, skips);
            for plan in &batch.plans {
                sync.plan(plan)?;
            }
            for payment in &batch.payments {
                sync.payment(payment)?;
            }
            for customer in &batch.customers {
                sync.customer(customer, false)?;
            }
            sync.finish()
        })
    }
}

/// `SourceSync`.
struct SourceSync<'s, 'a, 'k> {
    store: &'s Store<'a>,
    source: &'s Source,
    skips: &'k mut Skips,
    write: Write<'s, 'a>,
    resolved: HashMap<String, Option<String>>,
    emails: Option<HashMap<String, Vec<String>>>,
    changed: bool,
}

fn s(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn opt(value: &Option<String>) -> Value {
    value.as_ref().map_or(Value::Null, |text| Value::String(text.clone()))
}

/// A column as a details value: `isString(from) || typeof from === "number" ? from : null`.
fn detail(row: &Row, key: &str) -> Value {
    match row.get(key) {
        Some(value @ (Value::String(_) | Value::Number(_))) => value.clone(),
        _ => Value::Null,
    }
}

/// `===` of a column value and a new value.
fn same(row: &Row, key: &str, value: &Value) -> bool {
    match (row.get(key), value) {
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Some(current), _) => current == value,
        (None, _) => false,
    }
}

fn bound(value: &Value) -> SqlValue {
    match value {
        Value::String(value) => text(value),
        Value::Number(value) => num(value.as_f64().unwrap_or(0.0)),
        _ => SqlValue::Null,
    }
}

impl<'s, 'a, 'k> SourceSync<'s, 'a, 'k> {
    fn new(store: &'s Store<'a>, source: &'s Source, skips: &'k mut Skips) -> Self {
        let actor = Actor { kind: "source", id: Some(source.kind.clone()), name: None };
        Self {
            store,
            source,
            skips,
            write: Write::new(store, actor, None),
            resolved: HashMap::new(),
            emails: None,
            changed: false,
        }
    }

    fn finish(mut self) -> CrmResult<bool> {
        self.write.finish()?;
        Ok(self.changed)
    }

    fn record(&mut self, customer_id: &str, kind: &str, details: Vec<(&'static str, Value)>) -> CrmResult<()> {
        self.write.record(customer_id, kind, details)?;
        self.changed = true;
        Ok(())
    }

    fn row(&self, table: &str, reference: &str) -> CrmResult<Option<Row>> {
        sql::get(self.store.db, &format!("SELECT * FROM {table} WHERE source_ref = ?"), &[text(reference)])
    }

    fn own(&self, table: &str, id_column: &str, id: &str) -> CrmResult<()> {
        sql::run(
            self.store.db,
            &format!("UPDATE {table} SET source_id = ? WHERE {id_column} = ? AND source_id IS NOT ?"),
            &[text(&self.source.id), text(id), text(&self.source.id)],
        )?;
        Ok(())
    }

    /// `customer(customer, paying)`.
    fn customer(&mut self, customer: &SourceCustomer, paying: bool) -> CrmResult<Option<String>> {
        if let Some(known) = self.resolved.get(&customer.reference).cloned() {
            if let Some(known) = &known
                && paying
            {
                self.promote(known)?;
            }
            return Ok(known);
        }
        let customer_id = self.resolve(customer, paying)?;
        self.resolved.insert(customer.reference.clone(), customer_id.clone());
        Ok(customer_id)
    }

    fn resolve(&mut self, customer: &SourceCustomer, paying: bool) -> CrmResult<Option<String>> {
        let db = self.store.db;
        if sql::get(db, "SELECT 1 AS found FROM crm_source_ignored WHERE source_ref = ?", &[text(&customer.reference)])?
            .is_some()
        {
            return Ok(None);
        }
        if let Some(linked) = self.row("crm_customers", &customer.reference)? {
            let customer_id = required_string(&linked, "customer_id")?;
            self.own("crm_customers", "customer_id", &customer_id)?;
            if paying {
                self.promote(&customer_id)?;
            }
            return Ok(Some(customer_id));
        }
        if let Some(found) = self.find_match(customer)? {
            sql::run(
                db,
                "UPDATE crm_customers SET source_id = ?, source_ref = ?,
             stripe_customer_id = CASE WHEN stripe_customer_id = '' THEN ? ELSE stripe_customer_id END
           WHERE customer_id = ?",
                &[text(&self.source.id), text(&customer.reference), text(&customer.external_id), text(&found)],
            )?;
            let kind = self.source.kind.clone();
            self.record(&found, "customer-linked", vec![("source", s(&kind)), ("id", s(&customer.external_id))])?;
            if paying {
                self.promote(&found)?;
            }
            return Ok(Some(found));
        }
        let name = [cut(&customer.name, LIMIT_NAME), cut(&customer.email, LIMIT_NAME), cut(&customer.external_id, LIMIT_NAME)]
            .into_iter()
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let input = NewCustomer {
            name,
            texts: vec![
                ("contactEmail", cut(&customer.email, LIMIT_TEXT)),
                ("phone", cut(&customer.phone, LIMIT_TEXT)),
                ("stripeCustomerId", cut(&customer.external_id, LIMIT_TEXT)),
            ],
            status_id: Some(if paying { "customer" } else { "lead" }.to_owned()),
            owner_agent_id: None,
            method: Some("stripe".to_owned()),
            currency: customer.currency.clone(),
            tag_ids: Vec::new(),
        };
        let customer_id = self.write.create_customer(&input)?;
        sql::run(
            db,
            "UPDATE crm_customers SET source_id = ?, source_ref = ? WHERE customer_id = ?",
            &[text(&self.source.id), text(&customer.reference), text(&customer_id)],
        )?;
        self.changed = true;
        Ok(Some(customer_id))
    }

    /// `#match(customer)`.
    fn find_match(&mut self, customer: &SourceCustomer) -> CrmResult<Option<String>> {
        if let Some(by_id) = sql::get(
            self.store.db,
            "SELECT customer_id FROM crm_customers WHERE stripe_customer_id = ? AND source_ref IS NULL LIMIT 1",
            &[text(&customer.external_id)],
        )? {
            return Ok(Some(required_string(&by_id, "customer_id")?));
        }
        let email = js_trim(&customer.email).to_lowercase();
        if email.is_empty() {
            return Ok(None);
        }
        let found = self.email_index()?.get(&email).cloned().unwrap_or_default();
        Ok(if found.len() == 1 { found.into_iter().next() } else { None })
    }

    fn email_index(&mut self) -> CrmResult<&HashMap<String, Vec<String>>> {
        if self.emails.is_none() {
            let mut emails: HashMap<String, Vec<String>> = HashMap::new();
            let rows = sql::all(
                self.store.db,
                "SELECT customer_id, contact_email, billing_email FROM crm_customers
           WHERE source_ref IS NULL AND stripe_customer_id = ''",
                &[],
            )?;
            for row in rows {
                let customer_id = required_string(&row, "customer_id")?;
                let mut own: Vec<String> = Vec::new();
                for key in ["contact_email", "billing_email"] {
                    if let Some(Value::String(value)) = row.get(key) {
                        let value = js_trim(value).to_lowercase();
                        if !value.is_empty() && !own.contains(&value) {
                            own.push(value);
                        }
                    }
                }
                for email in own {
                    emails.entry(email).or_default().push(customer_id.clone());
                }
            }
            self.emails = Some(emails);
        }
        Ok(self.emails.get_or_insert_with(HashMap::new))
    }

    /// `#promote(customerId)`: a lead that pays becomes a customer.
    fn promote(&mut self, customer_id: &str) -> CrmResult<()> {
        let customer = self.store.customer_record(customer_id)?;
        if customer.status_id != "lead" {
            return Ok(());
        }
        let from = self.store.status("lead")?;
        let to = self.store.status("customer")?;
        sql::run(
            self.store.db,
            "UPDATE crm_customers SET status_id = ? WHERE customer_id = ?",
            &[text(&to.id), text(customer_id)],
        )?;
        self.record(
            customer_id,
            "status-changed",
            vec![("from", s(&from.id)), ("to", s(&to.id)), ("fromLabel", opt(&from.label)), ("toLabel", opt(&to.label))],
        )
    }

    /// `#owner(customer, currency, paying)`.
    fn owner(&mut self, customer: &SourceCustomer, currency: &str, paying: bool) -> CrmResult<Option<String>> {
        let Some(customer_id) = self.customer(customer, paying)? else { return Ok(None) };
        if self.store.customer_record(&customer_id)?.currency != currency {
            self.skips.currency += 1;
            return Ok(None);
        }
        Ok(Some(customer_id))
    }

    /// `plan(plan)`.
    fn plan(&mut self, plan: &SourcePlan) -> CrmResult<()> {
        let today = self.store.today();
        let active = plan.ends_on.as_ref().is_none_or(|ends_on| *ends_on >= today);
        let existing = self.row("crm_plans", &plan.reference)?;
        if existing.is_none() && !active {
            return Ok(());
        }
        let Some(every) = plan.every else {
            match &existing {
                None => self.skips.interval += 1,
                Some(existing) => self.plan_end(existing, plan.ends_on.as_deref(), &cut(&plan.name, LIMIT_LABEL))?,
            }
            return Ok(());
        };
        let Some(customer_id) = self.owner(&plan.customer, &plan.currency, active)? else { return Ok(()) };
        let name = cut(&plan.name, LIMIT_LABEL);
        let Some(existing) = existing else {
            let count = sql::get(
                self.store.db,
                "SELECT count(*) AS count FROM crm_plans WHERE customer_id = ?",
                &[text(&customer_id)],
            )?;
            let count = count.and_then(|row| row.get("count").and_then(Value::as_f64)).unwrap_or(0.0);
            if count >= LIMIT_CUSTOMER_PLANS as f64 {
                self.skips.limit += 1;
                return Ok(());
            }
            let at = self.write.at().to_owned();
            sql::run(
                self.store.db,
                "INSERT INTO crm_plans (plan_id, customer_id, name, amount_minor, every, starts_on, ends_on, source_id,
             source_ref, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    text(self.store.new_id()),
                    text(&customer_id),
                    text(&name),
                    num(plan.amount_minor),
                    text(every),
                    text(&plan.starts_on),
                    opt_text(plan.ends_on.clone()),
                    text(&self.source.id),
                    text(&plan.reference),
                    text(&at),
                    text(&at),
                ],
            )?;
            return self.record(
                &customer_id,
                "plan-created",
                vec![
                    ("plan", s(&name)),
                    ("amountMinor", number_value(plan.amount_minor)),
                    ("currency", s(&plan.currency)),
                    ("every", s(every)),
                    ("startsOn", s(&plan.starts_on)),
                    ("payment", Value::Null),
                ],
            );
        };
        let plan_id = required_string(&existing, "plan_id")?;
        let owner = required_string(&existing, "customer_id")?;
        self.own("crm_plans", "plan_id", &plan_id)?;
        let ends_on_value = opt(&plan.ends_on);
        if !same(&existing, "ends_on", &ends_on_value) && existing.get("ends_on") != Some(&Value::Null) {
            sql::run(self.store.db, "UPDATE crm_plans SET ends_on = NULL WHERE plan_id = ?", &[text(&plan_id)])?;
        }
        let before = match existing.get("name") {
            Some(Value::String(before)) => before.clone(),
            _ => name.clone(),
        };
        let changes: [(&'static str, &str, Value); 4] = [
            ("name", "name", s(&name)),
            ("amountMinor", "amount_minor", number_value(plan.amount_minor)),
            ("every", "every", s(every)),
            ("startsOn", "starts_on", s(&plan.starts_on)),
        ];
        for (field, column, to) in changes {
            if same(&existing, column, &to) {
                continue;
            }
            self.update("crm_plans", "plan_id", &plan_id, column, &to)?;
            let from = detail(&existing, column);
            let currency = plan.currency.clone();
            self.record(
                &owner,
                "plan-changed",
                vec![("plan", s(&before)), ("field", s(field)), ("from", from), ("to", to), ("currency", s(&currency))],
            )?;
        }
        self.plan_end(&existing, plan.ends_on.as_deref(), &name)
    }

    /// `#planEnd(existing, endsOn, name)`.
    fn plan_end(&mut self, existing: &Row, ends_on: Option<&str>, name: &str) -> CrmResult<()> {
        let value = ends_on.map_or(Value::Null, s);
        if same(existing, "ends_on", &value) {
            return Ok(());
        }
        let plan_id = required_string(existing, "plan_id")?;
        self.update("crm_plans", "plan_id", &plan_id, "ends_on", &value)?;
        if let Some(ends_on) = ends_on {
            let customer_id = required_string(existing, "customer_id")?;
            self.record(
                &customer_id,
                "plan-ended",
                vec![("plan", s(name)), ("endsOn", s(ends_on)), ("removedPayments", json!(0))],
            )?;
        }
        Ok(())
    }

    /// `payment(payment)`.
    fn payment(&mut self, payment: &SourcePayment) -> CrmResult<()> {
        let existing = self.row("crm_payments", &payment.reference)?;
        if payment.removed {
            let Some(existing) = existing else { return Ok(()) };
            if existing.get("paid_at") != Some(&Value::Null) {
                return Ok(());
            }
            let customer_id = required_string(&existing, "customer_id")?;
            sql::run(
                self.store.db,
                "DELETE FROM crm_payments WHERE payment_id = ?",
                &[text(required_string(&existing, "payment_id")?)],
            )?;
            let label = required_string(&existing, "label")?;
            return self.record(
                &customer_id,
                "payment-deleted",
                vec![
                    ("number", js_number(&existing, "number")),
                    ("label", s(&label)),
                    ("amountMinor", js_number(&existing, "amount_minor")),
                    ("currency", s(&payment.currency)),
                    ("paidAt", Value::Null),
                ],
            );
        }
        let paying = payment.paid_at.is_some();
        let Some(customer_id) = self.owner(&payment.customer, &payment.currency, paying)? else { return Ok(()) };
        let label = cut(&payment.label, LIMIT_LABEL);
        let plan_id = match &payment.plan_ref {
            None => None,
            Some(plan_ref) => match sql::get(
                self.store.db,
                "SELECT plan_id FROM crm_plans WHERE source_ref = ? AND customer_id = ?",
                &[text(plan_ref), text(&customer_id)],
            )? {
                Some(row) => optional_string(&row, "plan_id")?,
                None => None,
            },
        };
        let Some(existing) = existing else {
            let (_, number) = self.write.insert_payment(NewPayment {
                customer_id: &customer_id,
                plan_id,
                label: &label,
                amount_minor: payment.amount_minor,
                due_on: &payment.due_on,
                paid_at: payment.paid_at.clone(),
                method: Some("stripe".to_owned()),
                source: Some((&self.source.id, &payment.reference)),
            })?;
            return self.record(
                &customer_id,
                "payment-created",
                vec![
                    ("number", number_value(number)),
                    ("label", s(&label)),
                    ("amountMinor", number_value(payment.amount_minor)),
                    ("currency", s(&payment.currency)),
                    ("dueOn", s(&payment.due_on)),
                    ("paidAt", opt(&payment.paid_at)),
                ],
            );
        };
        let payment_id = required_string(&existing, "payment_id")?;
        let owner = required_string(&existing, "customer_id")?;
        let number = js_number(&existing, "number");
        self.own("crm_payments", "payment_id", &payment_id)?;
        if let Some(plan_id) = &plan_id
            && !same(&existing, "plan_id", &s(plan_id))
        {
            self.update("crm_payments", "payment_id", &payment_id, "plan_id", &s(plan_id))?;
        }
        let changes: [(&'static str, &str, Value); 3] = [
            ("label", "label", s(&label)),
            ("amountMinor", "amount_minor", number_value(payment.amount_minor)),
            ("dueOn", "due_on", s(&payment.due_on)),
        ];
        for (field, column, to) in changes {
            if same(&existing, column, &to) {
                continue;
            }
            self.update("crm_payments", "payment_id", &payment_id, column, &to)?;
            let from = detail(&existing, column);
            let currency = payment.currency.clone();
            self.record(
                &owner,
                "payment-changed",
                vec![("number", number.clone()), ("field", s(field)), ("from", from), ("to", to), ("currency", s(&currency))],
            )?;
        }
        let paid_at = optional_string(&existing, "paid_at")?;
        if paid_at == payment.paid_at {
            return Ok(());
        }
        self.update("crm_payments", "payment_id", &payment_id, "paid_at", &opt(&payment.paid_at))?;
        match (&payment.paid_at, &paid_at) {
            (None, _) => self.record(&owner, "payment-unpaid", vec![("number", number), ("label", s(&label))]),
            (Some(now_paid), None) => self.record(
                &owner,
                "payment-paid",
                vec![
                    ("number", number),
                    ("label", s(&label)),
                    ("amountMinor", number_value(payment.amount_minor)),
                    ("currency", s(&payment.currency)),
                    ("paidAt", s(now_paid)),
                ],
            ),
            (Some(now_paid), Some(before)) => self.record(
                &owner,
                "payment-changed",
                vec![("number", number), ("field", s("paidAt")), ("from", s(before)), ("to", s(now_paid))],
            ),
        }
    }

    /// `#update(table, idColumn, id, column, value)`.
    fn update(&self, table: &str, id_column: &str, id: &str, column: &str, value: &Value) -> CrmResult<()> {
        let at = self.write.at().to_owned();
        sql::run(
            self.store.db,
            &format!("UPDATE {table} SET {column} = ?, updated_at = ? WHERE {id_column} = ?"),
            &[bound(value), text(at), text(id)],
        )?;
        Ok(())
    }
}

/// `Number(existing[key])`.
fn js_number(row: &Row, key: &str) -> Value {
    match row.get(key) {
        Some(Value::Number(number)) => number_value(number.as_f64().unwrap_or(f64::NAN)),
        Some(Value::Null) => json!(0),
        _ => Value::Null,
    }
}
