// Messaging rows on the Rust `db:messaging.*` endpoints (CODEBOT_RUST_DB_MESSAGING). Rule: database/messaging-route.ts.
import { setMessagingRust } from "../../backend/database/messaging-route";
import type { SyncRustDb } from "./db-sync";

export function useRustMessagingBackend(db: SyncRustDb): void {
  setMessagingRust({ call: (method, params) => db.call(method, params) });
}
