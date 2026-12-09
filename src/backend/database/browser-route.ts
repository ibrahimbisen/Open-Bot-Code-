// CODEBOT_RUST_DB_BROWSER: the browser profile and proxy stores run on the Rust database only outside TS save steps
// (same rule as threads-route.ts and mcp-route.ts; lifted when the TS modules that use `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setBrowserRust(next: AreaRust | null): void {
  rust = next;
}

export function browserGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
