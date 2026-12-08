// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the parity fixtures pin the shape.
// The agent roster on the Rust `db:roster.*` endpoints with the synchronous API `CodeBotDatabase` already has.
// Agents cross the pipe as JSON text (`JSON.stringify`, like the TS store) so the stored `agent_json` is byte-identical.
import type { AgentSummary } from "@codebot/contracts/ipc";
import type { AgentModelChange } from "../../backend/database/agent-roster";
import { type AgentRosterBackend, setAgentRosterBackendFactory } from "../../backend/database/agent-roster-backend";
import type { SyncRustDb } from "./db-sync";

export class RustAgentRoster implements AgentRosterBackend {
  readonly #db: SyncRustDb;

  constructor(db: SyncRustDb) {
    this.#db = db;
  }

  listAgents(): AgentSummary[] {
    return this.#db.call<{ agentsJson: string[] }>("db:roster.list").agentsJson.map((text) => JSON.parse(text));
  }

  unclaimedThreads(): { threadId: string; agentId: string }[] {
    return this.#db.call("db:roster.unclaimedThreads");
  }

  latestRosterAgents(): unknown[] {
    return this.#db.call<{ agentsJson: string[] }>("db:roster.latest").agentsJson.map((text) => JSON.parse(text));
  }

  replaceAgents(commandId: string, agents: AgentSummary[], eventType: string, modelChange?: AgentModelChange): void {
    this.#db.call("db:roster.replace", {
      commandId,
      agentsJson: agents.map((agent) => JSON.stringify(agent)),
      eventType,
      payloadJson: JSON.stringify(modelChange ? { agents, modelChange } : { agents }),
    });
  }

  hardDeleteAgent(commandId: string, agentId: string, threadId: string | null, remainingAgents: AgentSummary[]): void {
    this.#db.call("db:roster.hardDelete", {
      commandId,
      agentId,
      ...(threadId === null ? {} : { threadId }),
      payloadJson: JSON.stringify({ agents: remainingAgents }),
    });
  }
}

export function useRustRosterBackend(db: SyncRustDb): void {
  setAgentRosterBackendFactory(() => new RustAgentRoster(db));
}
