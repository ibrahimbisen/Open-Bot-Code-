// MCP server rows on the Rust `db:mcp.*` endpoints (CODEBOT_RUST_DB_MCP). Rule: database/mcp-route.ts.
import { setMcpRust } from "../../backend/database/mcp-route";
import type { SyncRustDb } from "./db-sync";

export function useRustMcpBackend(db: SyncRustDb): void {
  setMcpRust({ call: (method, params) => db.call(method, params) });
}
