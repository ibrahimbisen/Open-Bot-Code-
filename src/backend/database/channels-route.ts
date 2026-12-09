// CODEBOT_RUST_DB_CHANNELS: the channel-area stores run on the Rust database only outside TS save steps (same rule as
// threads-route.ts; lifted when the TS modules that use `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setChannelsRust(next: AreaRust | null): void {
  rust = next;
}

export function channelsGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
