// Workflow rows on the Rust `db:workflows.*` endpoints (CODEBOT_RUST_DB_WORKFLOWS). Rule: database/workflows-route.ts.
import { setWorkflowsRust } from "../../backend/database/workflows-route";
import type { SyncRustDb } from "./db-sync";

export function useRustWorkflowsBackend(db: SyncRustDb): void {
  setWorkflowsRust({ call: (method, params) => db.call(method, params) });
}
