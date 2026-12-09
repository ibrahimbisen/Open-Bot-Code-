// CODEBOT_RUST_DB_MCP: the MCP server store runs on the Rust database only outside TS save steps (same rule as
// threads-route.ts and routines-route.ts; lifted when the TS modules that use `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setMcpRust(next: AreaRust | null): void {
  rust = next;
}

export function mcpGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
