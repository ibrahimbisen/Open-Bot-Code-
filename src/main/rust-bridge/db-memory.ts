// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the types name the shape the parity fixtures pin.
// biome-ignore-all lint/plugin: JSON payloads cross the process boundary as generic records.
// The agent-memory store on the Rust `db:memory.*` endpoints, with the synchronous API the agent code already uses
// (`AgentMemoryBackend`). Turned on by CODEBOT_RUST_DB_MEMORY (see `rustDbAreaEnabled` in ./db.ts).

import type {
  AgentMemory,
  AgentMemorySelection,
  AgentMemorySelectionChange,
  AgentMemorySelectionState,
} from "@codebot/contracts/ipc";
import { DEFAULT_AGENT_MEMORY_LIMIT } from "@codebot/contracts/ipc";
import {
  type AgentMemoryBackend,
  type RememberCommit,
  setAgentMemoryBackendFactory,
} from "../../backend/agent-memory-backend";
import { AgentMemorySelectionError, type SaveAutomaticMemoryInput } from "../../backend/agent-memory-store";
import { memorySitesForHost } from "../../backend/memory-store";
import { RustBridgeRpcError } from "./client";
import type { SyncRustDb } from "./db-sync";

const MEMORY_CODES = ["budget", "conflict", "user-controlled", "query", "missing"] as const;
const SITE_MEMORY_LIMIT = 5;

export class RustAgentMemoryStore implements AgentMemoryBackend {
  readonly #db: SyncRustDb;
  readonly #limit: () => number;

  constructor(db: SyncRustDb, limit: () => number = () => DEFAULT_AGENT_MEMORY_LIMIT) {
    this.#db = db;
    this.#limit = limit;
  }

  #call<T>(method: string, params: Record<string, unknown>): T {
    try {
      return this.#db.call<T>(`db:memory.${method}`, { ...params, memoryLimit: this.#limit() });
    } catch (error) {
      const reason =
        error instanceof RustBridgeRpcError ? (error.data as { reason?: string } | undefined)?.reason : undefined;
      const code = MEMORY_CODES.find((candidate) => candidate === reason);
      if (code && error instanceof Error) throw new AgentMemorySelectionError({ code, message: error.message });
      throw error;
    }
  }

  limit(): number {
    return this.#limit();
  }
  list(agentId: string): AgentMemory[] {
    return this.#call("list", { agentId });
  }
  get(agentId: string, memoryId: string): AgentMemory | null {
    return this.#call("get", { agentId, memoryId });
  }
  createManual(agentId: string, text: string): AgentMemory {
    return this.#call("createManual", { agentId, text });
  }
  updateManual(agentId: string, memoryId: string, text: string): AgentMemory {
    return this.#call("updateManual", { agentId, memoryId, text });
  }
  saveAutomatic(input: SaveAutomaticMemoryInput): AgentMemory | null {
    const params = Object.fromEntries(Object.entries(input).filter(([, value]) => value !== undefined));
    return this.#call("saveAutomatic", params);
  }
  delete(agentId: string, memoryId: string, expectedUpdatedAt?: string | null): boolean {
    return this.#call("delete", {
      agentId,
      memoryId,
      ...(expectedUpdatedAt === undefined ? {} : { expectedUpdatedAt }),
    });
  }
  clear(agentId: string): number {
    return this.#call("clear", { agentId });
  }
  duplicate(sourceAgentId: string, targetAgentId: string): AgentMemory[] {
    return this.#call("duplicate", { sourceAgentId, targetAgentId });
  }
  forHost(agentId: string, hostname: string, limit = SITE_MEMORY_LIMIT): AgentMemory[] {
    const sites = memorySitesForHost(hostname);
    return sites.length === 0 ? [] : this.#call("listForSites", { agentId, sites, limit });
  }
  listSelections(agentId: string): AgentMemorySelection[] {
    return this.#call("listSelections", { agentId });
  }
  getSelection(agentId: string, memoryId: string): AgentMemorySelection | null {
    return this.#call("getSelection", { agentId, memoryId });
  }
  selectionState(agentId: string): AgentMemorySelectionState {
    return this.#call("selectionState", { agentId });
  }
  setInclusions(
    agentId: string,
    changes: readonly AgentMemorySelectionChange[],
    actor: "user" | "agent",
  ): AgentMemorySelectionState {
    return this.#call("setInclusions", { agentId, changes, actor });
  }
  initializeSelection(agentId: string): void {
    this.#call("initializeSelection", { agentId });
  }
  search(agentId: string, query: string, limit = 5) {
    return this.#call<ReturnType<AgentMemoryBackend["search"]>>("search", { agentId, query, limit });
  }
  listPage(agentId: string, after: string | null = null) {
    return this.#call<ReturnType<AgentMemoryBackend["listPage"]>>("listPage", { agentId, after });
  }
  withMemoryTransaction<T>(_operation: () => T): T {
    throw new Error("Rust memory store: use commitRemember (the transaction runs inside Rust).");
  }
  commitRemember(commit: RememberCommit): boolean {
    return this.#call("commitRemember", { ...commit });
  }
}

/** Starts using the Rust store for every `AgentMemories` created from now on. */
export function useRustMemoryBackend(db: SyncRustDb): void {
  setAgentMemoryBackendFactory((limit) => new RustAgentMemoryStore(db, limit));
}
