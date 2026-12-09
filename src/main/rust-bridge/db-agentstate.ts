// Agent-state rows (waits, thread records, conversation runtime) on the Rust `db:agentstate.*` endpoints
// (CODEBOT_RUST_DB_AGENTSTATE). Rule: database/agentstate-route.ts.
import { setAgentStateRust } from "../../backend/database/agentstate-route";
import type { SyncRustDb } from "./db-sync";

export function useRustAgentStateBackend(db: SyncRustDb): void {
  setAgentStateRust({ call: (method, params) => db.call(method, params) });
}
