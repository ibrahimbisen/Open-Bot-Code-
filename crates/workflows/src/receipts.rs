//! Webhook receipt rules from `webhook-route-store.ts`: seven-day retention, delivery-id dedupe.
//! `ReceiptStore` is the seam for the SQL table `projection_webhook_receipts`; `MemoryReceipts` is the in-memory fake.
use crate::schedule::{parse_js_date, to_iso};

pub const RECEIPT_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// `webhookReceiptCutoff`: ISO text of `received_at - 7 days`. `Err` is the JS `RangeError` text for an unparsable date.
pub fn receipt_cutoff(received_at: &str) -> Result<String, String> {
    let ms = parse_js_date(received_at).ok_or_else(|| "Invalid time value".to_owned())?;
    Ok(to_iso(ms - RECEIPT_RETENTION_MS))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Receipt {
    pub owner_kind: String,
    pub routine_id: String,
    pub delivery_id: String,
    pub event_type: String,
    pub status: String,
    pub reason: Option<String>,
    pub run_id: Option<String>,
    pub received_at: String,
}

pub trait ReceiptStore {
    /// `hasWebhookReceipt`: same owner, routine and delivery id, not older than the cutoff.
    fn has(&self, owner_kind: &str, routine_id: &str, delivery_id: &str, received_at: &str) -> Result<bool, String>;
    /// `insertWebhookReceipt`: drops receipts older than the cutoff, then adds this one.
    fn insert(&mut self, receipt: Receipt) -> Result<(), String>;
}

#[derive(Default)]
pub struct MemoryReceipts {
    pub rows: Vec<Receipt>,
}

impl ReceiptStore for MemoryReceipts {
    fn has(&self, owner_kind: &str, routine_id: &str, delivery_id: &str, received_at: &str) -> Result<bool, String> {
        let cutoff = receipt_cutoff(received_at)?;
        Ok(self.rows.iter().any(|r| {
            r.owner_kind == owner_kind
                && r.routine_id == routine_id
                && r.delivery_id == delivery_id
                && r.received_at.as_str() >= cutoff.as_str()
        }))
    }
    fn insert(&mut self, receipt: Receipt) -> Result<(), String> {
        let cutoff = receipt_cutoff(&receipt.received_at)?;
        self.rows.retain(|r| r.received_at.as_str() >= cutoff.as_str());
        self.rows.push(receipt);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(delivery: &str, at: &str) -> Receipt {
        Receipt {
            owner_kind: "routine".into(),
            routine_id: "r".into(),
            delivery_id: delivery.into(),
            event_type: "push".into(),
            status: "started".into(),
            reason: None,
            run_id: None,
            received_at: at.into(),
        }
    }

    #[test]
    fn dedupes_and_prunes() {
        let mut store = MemoryReceipts::default();
        store.insert(receipt("d1", "2026-01-01T00:00:00.000Z")).unwrap();
        assert!(store.has("routine", "r", "d1", "2026-01-02T00:00:00.000Z").unwrap());
        assert!(!store.has("workflow", "r", "d1", "2026-01-02T00:00:00.000Z").unwrap());
        assert!(!store.has("routine", "r", "d1", "2026-01-09T00:00:00.000Z").unwrap());
        store.insert(receipt("d2", "2026-01-09T00:00:00.000Z")).unwrap();
        assert_eq!(store.rows.len(), 1);
        assert!(store.has("routine", "r", "d1", "x").is_err());
    }
}
