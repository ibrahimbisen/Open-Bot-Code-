// CRM statements on the Rust `db:crm.*` endpoints (CODEBOT_RUST_DB_CRM). Rule: database/crm-route.ts.
import { setCrmRust } from "../../backend/database/crm-route";
import type { SyncRustDb } from "./db-sync";

export function useRustCrmBackend(db: SyncRustDb): void {
  setCrmRust({ call: (method, params) => db.call(method, params) });
}
