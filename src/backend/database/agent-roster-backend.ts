// The roster operations `CodeBotDatabase` exposes, and the one place that picks the implementation. Default: the
// TypeScript `AgentRoster` on `node:sqlite`. With CODEBOT_RUST_DB_ROSTER on, the main process registers a factory
// (src/main/rust-bridge/db-roster.ts) returning a backend on the Rust `db:roster.*` endpoints. Both are synchronous.
// `getAgent`/`ensureThreadProjection` stay on the TS connection: the conversation writer calls them inside its own
// TS transactions (the "threads" area).
import type { AgentSummary } from "@codebot/contracts/ipc";
import type { AgentModelChange, AgentRoster } from "./agent-roster";
import { outsideTsTransaction, routedBackend } from "./area-route";
import type { DatabaseCore } from "./database-core";

export interface AgentRosterBackend {
  listAgents(): AgentSummary[];
  unclaimedThreads(): { threadId: string; agentId: string }[];
  latestRosterAgents(): unknown[];
  replaceAgents(commandId: string, agents: AgentSummary[], eventType: string, modelChange?: AgentModelChange): void;
  hardDeleteAgent(commandId: string, agentId: string, threadId: string | null, remainingAgents: AgentSummary[]): void;
}

let factory: (() => AgentRosterBackend) | null = null;

/** Called once at startup when CODEBOT_RUST_DB_ROSTER is on. `null` restores the TypeScript roster. */
export function setAgentRosterBackendFactory(next: (() => AgentRosterBackend) | null): void {
  factory = next;
}

/** The roster switch is on AND no TS transaction is open on this database (see area-route.ts). */
export function rosterGoToRust(core: Pick<DatabaseCore, "connection">, enabled: boolean = factory !== null): boolean {
  return enabled && outsideTsTransaction(core);
}

export function createAgentRosterBackend(
  roster: AgentRoster,
  core: Pick<DatabaseCore, "connection">,
): AgentRosterBackend {
  if (!factory) return roster;
  // The factory was set when this database was made; the switch stays on for this backend until the process ends.
  return routedBackend<AgentRosterBackend>(roster, factory(), () => rosterGoToRust(core, true));
}
