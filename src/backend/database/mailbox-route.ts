// CODEBOT_RUST_DB_MAILBOX: the SQL next to the mailbox (history transfer, provider history import and persistence,
// Claude session resume) runs on the Rust database only outside TS save steps (same rule as threads-route.ts; lifted
// when the TS modules that use `.connection` are ported). The mailbox state machine itself keeps no SQL.
import type { SQLOutputValue } from "node:sqlite";
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setMailboxRust(next: AreaRust | null): void {
  rust = next;
}

export function mailboxGoesToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}

type Arg = string | number | null;
type Row = Record<string, SQLOutputValue>;

/**
 * The statements of `db:mailbox.q`, by name. Each text must stay identical to the statement of the same name in
 * `crates/db/src/mailbox.rs`; `db-mailbox-routing.test.ts` runs every one on both sides.
 */
export const MAILBOX_SQL = {
  // agent-history-transfer.ts
  threadMessages:
    "SELECT message_json FROM projection_thread_messages WHERE thread_id = ? ORDER BY ordinal, message_id",
  // slash-commands/claude-session-resume.ts
  chatsOfSessions: `SELECT session.external_session_id AS session_id, session.thread_id AS thread_id
           FROM projection_provider_sessions session
           JOIN projection_threads thread ON thread.thread_id = session.thread_id
           WHERE thread.agent_id = ? AND session.provider = ? AND session.state = 'active'`,
  // provider-history-persistence.ts
  historyImportSession: `SELECT session_id, state, thread_id
         FROM provider_history_imports
         WHERE provider = ? AND external_session_id = ?
         ORDER BY updated_at DESC LIMIT 1`,
  providerSession: `SELECT id, thread_id
         FROM projection_provider_sessions
         WHERE provider = ? AND external_session_id = ?
         ORDER BY updated_at DESC LIMIT 1`,
  // provider-history-import.ts
  turnWaiting: `SELECT 1 AS waiting FROM provider_history_turns
         WHERE session_id = ? AND imported = 0 AND complete = 1 LIMIT 1`,
  storedTurnReport: `SELECT 1 AS found FROM projection_thread_messages
       WHERE thread_id = ? AND turn_id = ? AND author = 'assistant'
         AND (item_type = 'question_prompt' OR json_array_length(message_json, '$.attachments') > 0)
       LIMIT 1`,
  storedPromptTurnId: `SELECT turn_id FROM projection_thread_messages
         WHERE thread_id = ? AND message_id = ? AND author <> 'assistant' AND turn_id IS NOT NULL
         LIMIT 1`,
  narrationIdentity: `SELECT message_id FROM projection_thread_messages
       WHERE thread_id = ? AND turn_id = ?
         AND substr(message_id, 1, ?) = ?
       LIMIT 1`,
} as const;

export type MailboxStatement = keyof typeof MAILBOX_SQL | "storedTurnMessages";

/** `storedTurnMessages` has one `?` per message id after the thread id. */
function sqlOf(op: MailboxStatement, args: readonly Arg[]): string {
  if (op !== "storedTurnMessages") return MAILBOX_SQL[op];
  return `SELECT message_json FROM projection_thread_messages
       WHERE thread_id = ? AND message_id IN (${args
         .slice(1)
         .map(() => "?")
         .join(", ")})`;
}

/**
 * One catalogue statement: on Rust (`db:mailbox.q`) when the switch is on and `core` has no open TS transaction, else
 * the same statement on the TS connection.
 */
export function mailboxRows(core: Pick<DatabaseCore, "connection">, op: MailboxStatement, args: readonly Arg[]): Row[] {
  const via = mailboxGoesToRust(core);
  return via ? via.call<Row[]>("db:mailbox.q", { op, args }) : core.connection.prepare(sqlOf(op, args)).all(...args);
}

/** Like `mailboxRows`, for a statement that gives at most one row (`undefined` when none, as `.get`). */
export function mailboxRow(
  core: Pick<DatabaseCore, "connection">,
  op: MailboxStatement,
  args: readonly Arg[],
): Row | undefined {
  const via = mailboxGoesToRust(core);
  if (!via) return core.connection.prepare(sqlOf(op, args)).get(...args);
  return via.call<Row | null>("db:mailbox.q", { op, args }) ?? undefined;
}
