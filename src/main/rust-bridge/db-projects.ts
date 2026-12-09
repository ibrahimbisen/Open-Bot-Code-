// Project rows on the Rust `db:projects.*` endpoints (CODEBOT_RUST_DB_PROJECTS). Rule: database/projects-route.ts.
import { setProjectsRust } from "../../backend/database/projects-route";
import type { SyncRustDb } from "./db-sync";

export function useRustProjectsBackend(db: SyncRustDb): void {
  setProjectsRust({ call: (method, params) => db.call(method, params) });
}
