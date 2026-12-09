//! Thread tables, piece 1: thread summaries (`projection_thread_summaries`), port of `database/thread-summaries.ts`.
//!
//! Why only this piece so far: most thread code (conversation writer, pins, deletions, read marks, replay) runs
//! inside ONE TypeScript write transaction on the TS connection; a Rust call from inside it would wait for the
//! write lock TS itself holds. Those pieces must move together with the conversation writer (see status/p4-db.md).
//! A summary is saved by its own command, so it can move alone.

use crate::schema::Result;
use crate::store::{CodeBotDb, EventInput};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredThreadSummary {
    pub id: String,
    pub thread_id: String,
    pub through_message_id: Option<String>,
    pub text: String,
    pub estimated_tokens: i64,
    pub created_at: String,
}

pub struct ThreadSummaries<'a> {
    db: &'a CodeBotDb,
}

impl<'a> ThreadSummaries<'a> {
    pub fn new(db: &'a CodeBotDb) -> Self {
        Self { db }
    }

    /// `saveThreadSummary`. TypeScript makes the id and time and sends the event payload text
    /// (`JSON.stringify(summary)`, key order id, threadId, throughMessageId, text, estimatedTokens, createdAt).
    pub fn save(&self, summary: &StoredThreadSummary, payload_json: &str) -> Result<()> {
        self.db.dispatch(
            &format!("thread-summary:{}", summary.id),
            &[EventInput {
                aggregate_type: "thread".into(),
                aggregate_id: summary.thread_id.clone(),
                event_type: "thread.summary-created".into(),
                payload_json: payload_json.into(),
                occurred_at: Some(summary.created_at.clone()),
            }],
            |db, sequences| {
                db.connection().execute(
                    "INSERT INTO projection_thread_summaries
            (summary_id, thread_id, through_message_id, summary_text, estimated_tokens, created_at, last_event_sequence)
          VALUES (?, ?, ?, ?, ?, ?, ?)",
                    params![
                        summary.id,
                        summary.thread_id,
                        summary.through_message_id,
                        summary.text,
                        summary.estimated_tokens,
                        summary.created_at,
                        sequences.first().copied().unwrap_or(0)
                    ],
                )?;
                Ok(summary.clone())
            },
        )?;
        Ok(())
    }

    pub fn latest(&self, thread_id: &str) -> Result<Option<StoredThreadSummary>> {
        Ok(self
            .db
            .connection()
            .query_row(
                "SELECT summary_id, thread_id, through_message_id, summary_text, estimated_tokens, created_at
           FROM projection_thread_summaries WHERE thread_id = ? ORDER BY created_at DESC LIMIT 1",
                [thread_id],
                |r| {
                    Ok(StoredThreadSummary {
                        id: r.get(0)?,
                        thread_id: r.get(1)?,
                        through_message_id: r.get(2)?,
                        text: r.get(3)?,
                        estimated_tokens: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }
}
