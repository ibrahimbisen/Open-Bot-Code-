use super::{Migration, Result};
use rusqlite::Connection;

// A page read wrote its mailbox messages again on each read when only their key order differed from
// the rows (#2224), so a thread can hold thousands of identical `conversation.mailbox-reconciled`
// events in a row. An event goes only when the next event of its thread is the same type with the
// same payload. Replay merges a changed message into the one it names, so applying the same payload
// twice in a row gives what applying it once gives. The last event of each run stays, and with it
// the `last_event_sequence` that the rows it wrote point to.
fn delete_repeated_mailbox_reconciliations(db: &Connection) -> Result<()> {
    // `event_type` comes before `payload_json` in a row, so the scan reads a payload only for a pair of
    // reconcile events. The next event comes from the aggregate index.
    db.execute_batch(
        r#"
      INSERT INTO repeated_mailbox_reconciliations (sequence)
      SELECT event.sequence
      FROM orchestration_events event
      JOIN orchestration_events next ON next.sequence = (
        SELECT later.sequence FROM orchestration_events later
        WHERE later.aggregate_type = 'thread' AND later.aggregate_id = event.aggregate_id
          AND later.sequence > event.sequence
        ORDER BY later.sequence LIMIT 1
      )
      WHERE event.aggregate_type = 'thread' AND event.event_type = 'conversation.mailbox-reconciled'
        AND next.event_type = event.event_type AND next.payload_json = event.payload_json"#,
    )?;
    db.execute_batch(
        r#"
      DELETE FROM projection_thread_activities
      WHERE activity_type = 'conversation.mailbox-reconciled'
        AND last_event_sequence IN (SELECT sequence FROM repeated_mailbox_reconciliations)"#,
    )?;
    db.execute_batch(
        "DELETE FROM orchestration_events WHERE sequence IN (SELECT sequence FROM repeated_mailbox_reconciliations)",
    )
}

// REVIEW: copy of the `deleteOrphanReceipts` helper of the frozen 0008 baseline migration. There is no
// Rust `m0008` helper to call yet in this crate, so the frozen SQL is copied here. Point this at the
// shared helper once `m0008.rs` exports it.
fn delete_orphan_receipts(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"DELETE FROM orchestration_command_receipts
    WHERE NOT EXISTS (
      SELECT 1 FROM orchestration_events
      WHERE orchestration_events.command_id = orchestration_command_receipts.command_id
    )"#,
    )
}

// Deletes many large rows, so the file gets smaller only after a vacuum.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch("CREATE TEMP TABLE repeated_mailbox_reconciliations (sequence INTEGER PRIMARY KEY)")?;
    let work = delete_repeated_mailbox_reconciliations(db);
    // The temp table is dropped even when the work fails, as in a `finally`.
    let dropped = db.execute_batch("DROP TABLE temp.repeated_mailbox_reconciliations");
    dropped?;
    work?;
    delete_orphan_receipts(db)
}

pub static MIGRATION: Migration = Migration {
    version: 39,
    name: "repeated-mailbox-reconciliations",
    disable_foreign_keys: false,
    vacuum_after_commit: true,
    up,
};
