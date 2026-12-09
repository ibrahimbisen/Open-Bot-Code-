// The SQL next to the mailbox (history transfer, provider history import, session resume) on the Rust `db:mailbox.*`
// endpoints (CODEBOT_RUST_DB_MAILBOX). Rule: database/mailbox-route.ts.
import { setMailboxRust } from "../../backend/database/mailbox-route";
import type { SyncRustDb } from "./db-sync";

export function useRustMailboxBackend(db: SyncRustDb): void {
  setMailboxRust({ call: (method, params) => db.call(method, params) });
}
