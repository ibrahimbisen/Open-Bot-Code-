import { createCodeBotLogger } from "@codebot/logging";

// The decision state of context compaction, taken out of `ContextCompaction` so that it can live on either side:
// here (default) or in the Rust runtime (flag CODEBOT_RUST_RUNTIME, see context-budget-port.ts). It holds no timers, no
// provider client and no UI text. The logic is the same as the class had, line for line. Errors the class used to emit
// are collected as codes (`takeErrors`) so that the caller emits them after the call.
//
// The Rust copy is crates/runtime/src/context_budget.rs; both are checked against the same recorded traces.

const logger = createCodeBotLogger("context-compaction");

export const CONTEXT_COMPACTION_THRESHOLD = 0.65;
const INEFFECTIVE_COMPACTION_SHARE = CONTEXT_COMPACTION_THRESHOLD - 0.1;
const INEFFECTIVE_COMPACTION_LIMIT = 2;
const FAILED_COMPACTION_LIMIT = 2;
const REPEATED_COMPACTION_LIMIT = 2;
const RETRY_COMPACTION_SHARE = 0.5;
const CHARACTERS_PER_TOKEN = 4;

export type BudgetPhase = "idle" | "requested" | "running" | "stopping";

export interface ThreadContextBudget {
  usedTokens: number;
  contextWindow: number;
  pending: boolean;
  phase: BudgetPhase;
  compactionTurnId: string | null;
  lastCompactedTokens: number | null;
  ineffectiveCompactions: number;
  failedCompactions: number;
  awaitingUsage: boolean;
  compactionResultTokens: number | null;
  repeatedCompactions: number;
}

export interface BudgetUsage {
  usedTokens: number;
  windowTokens: number;
  nativeManaged: boolean;
  autoCompactAt: number | null;
  estimated: boolean;
}

export interface ClientCaps {
  mode: "events" | "request" | "handoff" | "native" | "unsupported" | "none" | undefined;
  compactsOnDemand: boolean;
}

export type CompactionStatus = "running" | "completed" | "failed";
export type TokenComparison = "context" | "none";
export type DeadlineAction = { action: "stop"; turnId: string } | { action: "abandon" };

interface DisplayFlags {
  usage: BudgetUsage | null;
  compaction: { status: CompactionStatus; beforeTokens?: number; afterTokens?: number } | null;
}

interface Hold {
  agentId: string;
  turnId: string | null;
}

export function minimumGrowth(contextWindow: number): number {
  return Math.max(1_024, Math.floor(contextWindow * 0.05));
}

function unknownBudget(): ThreadContextBudget {
  return {
    usedTokens: 0,
    contextWindow: 1,
    pending: false,
    phase: "idle",
    compactionTurnId: null,
    lastCompactedTokens: null,
    ineffectiveCompactions: 0,
    failedCompactions: 0,
    awaitingUsage: false,
    compactionResultTokens: null,
    repeatedCompactions: 0,
  };
}

function stopped(budget: ThreadContextBudget): boolean {
  return (
    budget.ineffectiveCompactions >= INEFFECTIVE_COMPACTION_LIMIT || budget.failedCompactions >= FAILED_COMPACTION_LIMIT
  );
}

export function compactsOnRequestMode(mode: ClientCaps["mode"]): boolean {
  return mode === "events" || mode === "request" || mode === "handoff";
}

function compactsWhenAsked(client: ClientCaps, hasReason: boolean): boolean {
  return compactsOnRequestMode(client.mode) || (hasReason && client.compactsOnDemand);
}

export class ContextBudgetState {
  readonly #budgets = new Map<string, ThreadContextBudget>();
  readonly #compacting = new Map<string, Hold>();
  readonly #display = new Map<string, DisplayFlags>();
  readonly #awaitingPostCompaction = new Set<string>();
  readonly #usageWhileCompacting = new Map<string, BudgetUsage>();
  readonly #estimating = new Set<string>();
  readonly #generations = new Map<string, number>();
  #generation = 0;
  #errors: string[] = [];

  /** Error codes emitted since the last call. */
  takeErrors(): string[] {
    const errors = this.#errors;
    this.#errors = [];
    return errors;
  }

  // ---- reads (synchronous on both sides) ----
  phase(threadId: string): BudgetPhase | null {
    return this.#budgets.get(threadId)?.phase ?? null;
  }

  generation(threadId: string): number {
    return this.#generations.get(threadId) ?? 0;
  }

  requested(threadId: string): boolean {
    return this.#compacting.has(threadId);
  }

  isCompactionTurn(threadId: string, turnId: string): boolean {
    return this.#budgets.get(threadId)?.compactionTurnId === turnId;
  }

  heldThreads(agentId: string): string[] {
    const held: string[] = [];
    for (const [threadId, compaction] of this.#compacting) if (compaction.agentId === agentId) held.push(threadId);
    return held;
  }

  usedTokens(threadId: string): number | null {
    return this.#budgets.get(threadId)?.usedTokens ?? null;
  }

  usedPercent(threadId: string): number | null {
    const budget = this.#budgets.get(threadId);
    return budget && budget.contextWindow > 1 ? Math.round((budget.usedTokens / budget.contextWindow) * 100) : null;
  }

  contextInputCharacters(threadId: string): number {
    const budget = this.#budgets.get(threadId);
    return budget && budget.contextWindow > 1 ? Math.min(120_000, Math.floor(budget.contextWindow * 2)) : 120_000;
  }

  // ---- display flags that change decisions ----
  observeUsage(threadId: string, usage: BudgetUsage): void {
    if (
      !Number.isFinite(usage.usedTokens) ||
      usage.usedTokens < 0 ||
      !Number.isFinite(usage.windowTokens) ||
      usage.windowTokens <= 0
    )
      return;
    const display = this.#display.get(threadId) ?? { usage: null, compaction: null };
    display.usage = usage;
    if (display.compaction?.status === "running") this.#usageWhileCompacting.set(threadId, usage);
    const after = display.compaction?.status === "completed" && this.#awaitingPostCompaction.delete(threadId);
    if (after && display.compaction) display.compaction.afterTokens = usage.usedTokens;
    this.#display.set(threadId, display);
  }

  observeCompaction(threadId: string, status: CompactionStatus, tokenComparison: TokenComparison = "context"): void {
    const display = this.#display.get(threadId) ?? { usage: null, compaction: null };
    if (status === "running" && display.compaction?.status === "running") return;
    if (status !== "completed") this.#usageWhileCompacting.delete(threadId);
    const previous =
      status === "running"
        ? display.compaction?.status === "running"
          ? display.compaction
          : null
        : display.compaction;
    const compaction: NonNullable<DisplayFlags["compaction"]> = { status, ...(previous ?? {}) };
    compaction.status = status;
    display.compaction = compaction;
    const before = previous ? previous.beforeTokens : display.usage?.usedTokens;
    if (tokenComparison === "none") {
      delete compaction.beforeTokens;
      delete compaction.afterTokens;
    } else if (before !== undefined) compaction.beforeTokens = before;
    this.#awaitingPostCompaction.delete(threadId);
    if (tokenComparison === "context" && status === "running") this.#estimating.add(threadId);
    else this.#estimating.delete(threadId);
    if (tokenComparison === "context" && status === "completed" && compaction.afterTokens === undefined)
      this.#awaitingPostCompaction.add(threadId);
    this.#display.set(threadId, display);
  }

  abandonCompaction(threadId: string): void {
    if (this.#display.get(threadId)?.compaction?.status === "running") this.observeCompaction(threadId, "failed");
  }

  beginTurn(threadId: string): void {
    this.#awaitingPostCompaction.delete(threadId);
  }

  replayUsageWhileCompacting(threadId: string): void {
    const usage = this.#usageWhileCompacting.get(threadId);
    this.#usageWhileCompacting.delete(threadId);
    if (usage) this.observeUsage(threadId, usage);
  }

  // ---- the budget ----
  /** `usedTokens` and `contextWindow` are `finiteNumberOrNull` of the provider payload. */
  updateBudget(threadId: string, usedTokens: number | null, contextWindow: number | null): void {
    if (usedTokens === null || usedTokens < 0 || contextWindow === null || contextWindow <= 0) return;
    if (this.#estimating.has(threadId)) return;

    let budget = this.#budgets.get(threadId);
    if (!budget) {
      budget = { ...unknownBudget(), usedTokens, contextWindow };
      this.#addBudget(threadId, budget);
    }
    budget.usedTokens = usedTokens;
    budget.contextWindow = contextWindow;
    const afterCompaction = budget.awaitingUsage || this.#awaitingPostCompaction.has(threadId);
    budget.awaitingUsage = false;
    if (afterCompaction) {
      budget.compactionResultTokens = usedTokens;
      this.#checkCompaction(budget);
    }

    const pressured = usedTokens / contextWindow >= CONTEXT_COMPACTION_THRESHOLD;
    if (!pressured) {
      budget.pending = false;
      budget.lastCompactedTokens = null;
      budget.failedCompactions = 0;
      if (usedTokens / contextWindow < INEFFECTIVE_COMPACTION_SHARE) budget.ineffectiveCompactions = 0;
      return;
    }
    if (budget.phase !== "idle") return;
    if (stopped(budget)) {
      budget.pending = false;
      return;
    }
    if (budget.lastCompactedTokens !== null && usedTokens < budget.lastCompactedTokens + minimumGrowth(contextWindow)) {
      return;
    }
    budget.pending = true;
  }

  #addBudget(threadId: string, budget: ThreadContextBudget): void {
    this.#budgets.set(threadId, budget);
    this.#generation += 1;
    this.#generations.set(threadId, this.#generation);
  }

  retrying(threadId: string): boolean {
    const budget = this.#budgets.get(threadId);
    if (
      !budget ||
      budget.contextWindow <= 1 ||
      budget.usedTokens / budget.contextWindow < RETRY_COMPACTION_SHARE ||
      stopped(budget) ||
      budget.awaitingUsage
    )
      return false;
    if (budget.phase === "idle") budget.pending = true;
    return true;
  }

  expectInput(threadId: string, characters: number): void {
    const budget = this.#budgets.get(threadId);
    if (
      !budget ||
      budget.pending ||
      budget.phase !== "idle" ||
      budget.contextWindow <= 1 ||
      stopped(budget) ||
      (budget.lastCompactedTokens !== null && budget.usedTokens <= budget.lastCompactedTokens)
    )
      return;
    const estimated = budget.usedTokens + Math.ceil(characters / CHARACTERS_PER_TOKEN);
    if (estimated / budget.contextWindow < CONTEXT_COMPACTION_THRESHOLD) return;
    budget.pending = true;
    logger.info("The next input fills the session, so it compacts first.", {
      usedPercent: Math.round((budget.usedTokens / budget.contextWindow) * 100),
      estimatedPercent: Math.round((estimated / budget.contextWindow) * 100),
    });
  }

  repeatsCompaction(threadId: string): boolean {
    const budget = this.#budgets.get(threadId);
    if (!budget || budget.compactionResultTokens === null || budget.contextWindow <= 1) return false;
    const grown = budget.usedTokens - budget.compactionResultTokens >= minimumGrowth(budget.contextWindow);
    budget.compactionResultTokens = null;
    budget.repeatedCompactions = grown ? 0 : budget.repeatedCompactions + 1;
    if (!grown)
      logger.warn("The provider compacted again with no growth since the last compaction.", {
        usedPercent: Math.round((budget.usedTokens / budget.contextWindow) * 100),
        repeatedCompactions: budget.repeatedCompactions,
      });
    return budget.repeatedCompactions >= REPEATED_COMPACTION_LIMIT;
  }

  #checkCompaction(budget: ThreadContextBudget): void {
    const share = budget.usedTokens / budget.contextWindow;
    if (share < INEFFECTIVE_COMPACTION_SHARE) {
      budget.ineffectiveCompactions = 0;
      return;
    }
    budget.ineffectiveCompactions += 1;
    logger.warn("A compaction left the session almost full.", {
      usedPercent: Math.round(share * 100),
      contextWindow: budget.contextWindow,
      ineffectiveCompactions: budget.ineffectiveCompactions,
    });
    if (budget.ineffectiveCompactions === INEFFECTIVE_COMPACTION_LIMIT)
      this.#errors.push("context_compaction_ineffective");
  }

  countFailure(threadId: string): void {
    const budget = this.#budgets.get(threadId);
    if (!budget) return;
    budget.failedCompactions += 1;
    logger.warn("A compaction failed.", { failedCompactions: budget.failedCompactions });
    if (budget.failedCompactions === FAILED_COMPACTION_LIMIT) this.#errors.push("context_compaction_stopped");
  }

  /** `client` is null when the agent or its client is unknown. */
  reserve(
    agentId: string,
    threadId: string,
    manual: boolean,
    turnId: string | null,
    hasReason: boolean,
    client: ClientCaps | null,
    rotatesSession: boolean,
  ): boolean {
    if (!client || !compactsWhenAsked(client, hasReason)) return false;
    if (client.mode === "handoff" && !rotatesSession) return false;
    const budget = this.#budgets.get(threadId) ?? (manual ? unknownBudget() : undefined);
    if (!(budget?.pending || (manual && budget)) || budget.phase !== "idle" || this.#compacting.has(threadId)) {
      return false;
    }
    if (this.#budgets.get(threadId) !== budget) this.#addBudget(threadId, budget);
    budget.phase = "requested";
    this.#compacting.set(threadId, { agentId, turnId });
    this.observeCompaction(threadId, "running");
    return true;
  }

  dropReservation(agentId: string, threadId: string, turnId: string): void {
    const compaction = this.#compacting.get(threadId);
    if (compaction?.turnId === turnId && compaction.agentId === agentId) this.abandon(agentId, threadId);
  }

  clearHoldTurn(threadId: string): void {
    const reservation = this.#compacting.get(threadId);
    if (reservation) reservation.turnId = null;
  }

  claimTurn(agentId: string, threadId: string, turnId: string): boolean {
    const budget = this.#budgets.get(threadId);
    if (budget?.phase !== "requested" || this.#compacting.get(threadId)?.agentId !== agentId) return false;
    budget.phase = "running";
    budget.compactionTurnId = turnId;
    return true;
  }

  markCompacted(threadId: string): void {
    const budget = this.#budgets.get(threadId);
    if (!budget) return;
    budget.pending = false;
    budget.lastCompactedTokens = budget.usedTokens;
    budget.awaitingUsage = true;
  }

  /** `budget.lastCompactedTokens = budget.usedTokens`, the failure paths of `request`. */
  rememberUsed(threadId: string): void {
    const budget = this.#budgets.get(threadId);
    if (budget) budget.lastCompactedTokens = budget.usedTokens;
  }

  finish(agentId: string, threadId: string, completed: boolean): void {
    const budget = this.#budgets.get(threadId);
    if (budget && completed) budget.failedCompactions = 0;
    if (budget && !completed) {
      budget.lastCompactedTokens = budget.usedTokens;
      if (budget.phase !== "stopping") {
        logger.warn("A compaction turn did not complete.", { status: "failed" });
        this.#errors.push("context_compaction_failed");
        this.countFailure(threadId);
      }
    }
    this.observeCompaction(threadId, completed ? "completed" : "failed");
    this.release(agentId, threadId);
  }

  /** The deadline fired: record the timeout and say how to stop. The caller owns the timer and the interrupt. */
  deadlineExpired(agentId: string, threadId: string): DeadlineAction {
    this.#errors.push("context_compaction_timeout");
    this.countFailure(threadId);
    const budget = this.#budgets.get(threadId);
    if (budget) budget.lastCompactedTokens = budget.usedTokens;
    const turnId = budget?.compactionTurnId;
    if (budget?.phase === "running" && turnId) {
      budget.phase = "stopping";
      return { action: "stop", turnId };
    }
    void agentId;
    return { action: "abandon" };
  }

  abandon(agentId: string, threadId: string): void {
    this.observeCompaction(threadId, "failed");
    this.release(agentId, threadId);
  }

  release(agentId: string, threadId: string): void {
    const budget = this.#budgets.get(threadId);
    if (budget) {
      budget.pending = false;
      budget.phase = "idle";
      budget.compactionTurnId = null;
    }
    if (this.#compacting.get(threadId)?.agentId === agentId) this.#compacting.delete(threadId);
  }

  /** Handoff: the session moved from `threadId` to `next`. `compactedTokens` is the used size read before the rotation. */
  rotated(threadId: string, next: string, compactedTokens: number | null): void {
    this.#addBudget(next, {
      ...unknownBudget(),
      lastCompactedTokens: compactedTokens,
      ineffectiveCompactions: this.#budgets.get(threadId)?.ineffectiveCompactions ?? 0,
      awaitingUsage: true,
    });
  }

  forgetThread(threadId: string): void {
    this.#budgets.delete(threadId);
    this.#generations.delete(threadId);
    this.#display.delete(threadId);
    this.#awaitingPostCompaction.delete(threadId);
    this.#usageWhileCompacting.delete(threadId);
    this.#estimating.delete(threadId);
  }

  endThread(threadId: string): void {
    this.#compacting.delete(threadId);
    this.forgetThread(threadId);
  }

  /** Returns the threads whose hold was dropped. */
  forgetAgent(agentId: string): string[] {
    const released: string[] = [];
    for (const [threadId, compaction] of this.#compacting)
      if (compaction.agentId === agentId) {
        this.#compacting.delete(threadId);
        released.push(threadId);
      }
    return released;
  }

  reset(): void {
    this.#budgets.clear();
    this.#compacting.clear();
    this.#display.clear();
    this.#awaitingPostCompaction.clear();
    this.#usageWhileCompacting.clear();
    this.#estimating.clear();
    this.#generations.clear();
    this.#errors = [];
  }
}
