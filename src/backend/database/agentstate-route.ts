// CODEBOT_RUST_DB_AGENTSTATE: the agent-state stores (waits, thread records, conversation runtime rows) run on the Rust
// database only outside TS save steps (same rule as threads-route.ts; lifted when the TS modules that use
// `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setAgentStateRust(next: AreaRust | null): void {
  rust = next;
}

export function agentStateGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
