// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the parity fixtures pin the shape.
// biome-ignore-all lint/plugin: JSON payloads cross the process boundary as generic records.
// The usage tables on the Rust `db:usage.*` endpoints, synchronous like the TS `AgentUsage`. TypeScript still does the
// parts that need JS semantics: the sample digest (sha-256 over `JSON.stringify`), token decoding, the reported-cost
// basis text, and the skill-load price (Rust has the price list too, for `record`; skill loads keep the TS price so
// nothing changes for them).
import { createHash } from "node:crypto";
import { decodeUsageTokens } from "@codebot/contracts/ipc";
import { estimateUsageCost } from "../../backend/agent/usage-pricing";
import {
  type AgentUsageBackend,
  reportedCostBasis,
  type SkillLoadSample,
  setAgentUsageBackend,
  type TurnModelUsage,
  type UsageSample,
} from "../../backend/database/agent-usage";
import type { SyncRustDb } from "./db-sync";

/** The `db:usage.record` parameters of a sample (digest and basis text are computed here, with JS semantics). */
export function usageRecordParams(sample: UsageSample): Record<string, unknown> {
  const tokens = decodeUsageTokens(sample.tokens);
  const digest = createHash("sha256")
    .update(JSON.stringify([sample.counterId, sample.turnId, tokens, sample.reportedCost]))
    .digest("hex");
  const optional = Object.fromEntries(
    Object.entries({
      reportedCost: sample.reportedCost ?? undefined,
      occurredAt: sample.occurredAt,
      lastRequestInputTokens: sample.lastRequestInputTokens ?? undefined,
      smallestRequestInputTokens: sample.smallestRequestInputTokens ?? undefined,
      previousTokens: sample.previousTokens ? decodeUsageTokens(sample.previousTokens) : undefined,
      costCounterId: sample.costCounterId,
    }).filter(([, value]) => value !== undefined),
  );
  return {
    agentId: sample.agentId,
    sessionId: sample.sessionId,
    turnId: sample.turnId,
    provider: sample.provider,
    model: sample.model,
    counterId: sample.counterId,
    tokens,
    baseline: sample.baseline,
    zeroCostUnpriced: sample.zeroCostUnpriced === true,
    digest,
    reportedBasis: reportedCostBasis(sample.provider),
    ...optional,
  };
}

export class RustAgentUsage implements AgentUsageBackend {
  readonly #db: SyncRustDb;

  constructor(db: SyncRustDb) {
    this.#db = db;
  }

  collectionStartedAt(): string {
    return this.#db.call("db:usage.collectionStartedAt");
  }
  reroute(agentId: string, sessionId: string, turnId: string, model: string): void {
    this.#db.call("db:usage.reroute", { agentId, sessionId, turnId, model });
  }
  turnModel(agentId: string, sessionId: string, turnId: string): string | null {
    return this.#db.call("db:usage.turnModel", { agentId, sessionId, turnId });
  }
  startTurn(agentId: string, sessionId: string, turnId: string, provider: string, model: string): void {
    this.#db.call("db:usage.startTurn", { agentId, sessionId, turnId, provider, model });
  }
  readTurn(agentId: string, turnId: string, since: string): TurnModelUsage[] {
    return this.#db.call("db:usage.readTurn", { agentId, turnId, since });
  }
  readTurnTotals(agentId: string, turnId: string, since: string) {
    return this.#db.call<{ tokens: number; cachedInput: number; costUsd: number | null } | null>(
      "db:usage.readTurnTotals",
      { agentId, turnId, since },
    );
  }
  record(sample: UsageSample): void {
    this.#db.call("db:usage.record", usageRecordParams(sample));
  }
  recordSkillLoad(sample: SkillLoadSample): void {
    const cost =
      sample.tokens === null
        ? null
        : estimateUsageCost(
            sample.provider,
            sample.model,
            { uncachedInput: sample.tokens, cachedInput: 0, cacheCreation: 0, output: 0 },
            null,
            null,
            sample.occurredAt,
          ).cost;
    this.#db.call("db:usage.recordSkillLoad", { ...sample, cost });
  }
}

export function useRustUsageBackend(db: SyncRustDb): void {
  setAgentUsageBackend(new RustAgentUsage(db));
}
