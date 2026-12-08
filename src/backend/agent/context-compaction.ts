import { randomUUID } from "node:crypto";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import type {
  AgentContextCategoryUsage,
  AgentContextCompactionReason,
  AgentContextState,
} from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect, Schema } from "effect";
import type { AgentClient } from "../agent-client";
import type { AgentStore } from "../agent-store";
import { causeHelpers } from "../effect-boundary";
import { decodeRecordResponse, getRecord } from "../protocol";
import { finiteNumberOrNull } from "./account-usage";
import { CacheExpiryCompaction } from "./cache-expiry-compaction";
import { type ClientCaps, ContextBudgetState } from "./context-budget";
import { type BudgetPort, type BudgetResult, typeScriptBudget } from "./context-budget-port";
import type { FailureContext } from "./failure-signal";
import type { ProviderPort } from "./provider-runtime";
import type { ThreadOperationFailed } from "./thread-lifecycle";
import { agentWorkingDirectory } from "./workspace-sandbox";

export { CONTEXT_COMPACTION_THRESHOLD } from "./context-budget";

const CONTEXT_COMPACTION_TIMEOUT_MS = 120_000;
const CONTEXT_COMPACTION_RUN_FACTOR = 10;
const CONTEXT_COMPACTION_RETRY_FACTOR = 5;
export const USAGE_CHANGE_DELAY_MS = 250;

export interface ContextCompactionOptions {
  timeoutMs?: number | undefined;
  cacheExpiryDelayMs?: number | undefined;
  cacheExpiryEnabled?: (() => boolean) | undefined;
  store: AgentStore;
  providers: ProviderPort;
  /**
   * Owner of the budget decisions. Default: the TypeScript `ContextBudgetState`. With the Rust runtime (flag
   * CODEBOT_RUST_RUNTIME) pass `rustBudget(rust)`; the timers, provider requests and UI display stay here.
   */
  budget?: BudgetPort | undefined;
  emitError(code: string, error: unknown, agentId?: string, context?: FailureContext): void;
  scheduleDrain(agentId: string): void;
  rotateSession(
    agentId: string,
    client: AgentClient,
    threadId: string,
  ): Effect.Effect<string | null, ThreadOperationFailed>;
  loadSession(agentId: string, client: AgentClient, threadId: string): Effect.Effect<boolean, ThreadOperationFailed>;
  rotatesSession(agentId: string, threadId: string): boolean;
  isStopping(): boolean;
  changed?(): void;
  compacted?(threadId: string): void;
  compactBeforeCacheExpiry?(agentId: string, threadId: string): void;
}

export function compactsOnRequest(mode: AgentClient["contextCompaction"]): boolean {
  return mode === "events" || mode === "request" || mode === "handoff";
}

function compactsInSession(client: AgentClient): boolean {
  return (
    client.contextCompaction === "events" ||
    client.contextCompaction === "request" ||
    (client.contextCompaction === "native" && client.compactsOnDemand === true)
  );
}

function compactsWhenAsked(client: AgentClient, reason: AgentContextCompactionReason | undefined): boolean {
  return compactsOnRequest(client.contextCompaction) || (reason !== undefined && client.compactsOnDemand === true);
}

function capsOf(client: AgentClient): ClientCaps {
  return { mode: client.contextCompaction, compactsOnDemand: client.compactsOnDemand === true };
}

interface CompactionHold {
  agentId: string;
  client: AgentClient | null;
  turnId: string | null;
}

interface RefusalHold {
  agentId: string;
  client: AgentClient;
  timer: NodeJS.Timeout;
}

// What stays here: the display for the UI, the timers, the provider requests and the holds that name a client.
// What the `BudgetPort` owns: budgets, who holds a compaction, the flags that decide when to compact.
// Every call that changes the budget is an Effect; reads that are used synchronously (`isCompactionTurn`, `heldThreads`,
// `usedPercent`) stay synchronous.
export class ContextCompaction {
  readonly #store: AgentStore;
  readonly #providers: ProviderPort;
  readonly #emitError: (code: string, error: unknown, agentId?: string, context?: FailureContext) => void;
  readonly #scheduleDrain: (agentId: string) => void;
  readonly #rotateSession: ContextCompactionOptions["rotateSession"];
  readonly #loadSession: ContextCompactionOptions["loadSession"];
  readonly #rotatesSession: ContextCompactionOptions["rotatesSession"];
  readonly #isStopping: () => boolean;
  readonly #budget: BudgetPort;
  readonly #holds = new Map<string, CompactionHold>();
  readonly #refusals = new Map<string, RefusalHold>();
  readonly #timeoutMs: number;
  readonly #runTimeoutMs: number;
  readonly #retryTimeoutMs: number;
  readonly #graceMs: number;
  readonly #display = new Map<string, Omit<AgentContextState, "agentId" | "threadId">>();
  readonly #awaitingPostCompaction = new Set<string>();
  readonly #usageWhileCompacting = new Map<string, NonNullable<AgentContextState["usage"]>>();
  readonly #durations = new Map<string, number>();
  readonly #changed: () => void;
  readonly #compacted: (threadId: string) => void;
  readonly #timers = new Map<string, NodeJS.Timeout>();
  readonly #deadlines = new Map<string, number>();
  readonly #retriedThreads = new Set<string>();
  readonly #reasons = new Map<string, AgentContextCompactionReason>();
  readonly #cacheExpiry: CacheExpiryCompaction;
  #usageTimer: NodeJS.Timeout | null = null;

  constructor(options: ContextCompactionOptions) {
    this.#changed = options.changed ?? (() => {});
    this.#compacted = options.compacted ?? (() => {});
    this.#timeoutMs = options.timeoutMs ?? CONTEXT_COMPACTION_TIMEOUT_MS;
    this.#runTimeoutMs = this.#timeoutMs * CONTEXT_COMPACTION_RUN_FACTOR;
    this.#retryTimeoutMs = this.#timeoutMs * CONTEXT_COMPACTION_RETRY_FACTOR;
    this.#graceMs = Math.ceil(this.#timeoutMs / 4);
    this.#store = options.store;
    this.#providers = options.providers;
    this.#budget = options.budget ?? typeScriptBudget(new ContextBudgetState());
    this.#emitError = options.emitError;
    this.#scheduleDrain = options.scheduleDrain;
    this.#rotateSession = options.rotateSession;
    this.#loadSession = options.loadSession;
    this.#rotatesSession = options.rotatesSession;
    this.#isStopping = options.isStopping;
    this.#cacheExpiry = new CacheExpiryCompaction({
      usedTokens: (threadId) => this.#display.get(threadId)?.usage?.usedTokens ?? null,
      start: (agentId, threadId) => options.compactBeforeCacheExpiry?.(agentId, threadId),
      delayMs: options.cacheExpiryDelayMs,
      enabled: options.cacheExpiryEnabled,
    });
  }

  get runTimeoutMs(): number {
    return this.#runTimeoutMs;
  }

  snapshot(): AgentContextState[] {
    return this.#store.list().flatMap((agent) => {
      const session = agent.threadId
        ? this.#store.database.activeProviderSession(agent.threadId, agent.provider)
        : null;
      const display = session ? this.#display.get(session.externalSessionId) : null;
      return display && agent.threadId ? [{ agentId: agent.id, threadId: agent.threadId, ...display }] : [];
    });
  }

  threadSnapshot(threads: Array<{ id: string; threadId: string }>): AgentContextState[] {
    if (this.#display.size === 0) return [];
    const agents = new Map(this.#store.list().map((agent) => [agent.id, agent]));
    return threads
      .flatMap(({ id: agentId, threadId }) => {
        const agent = agents.get(agentId);
        const session = agent ? this.#store.database.activeProviderSession(threadId, agent.provider) : null;
        const display = session ? this.#display.get(session.externalSessionId) : null;
        if (!agent || !display) return [];
        const handoff = this.#providers.clientForAgent(agent)?.contextCompaction === "handoff";
        const usage = display.usage && handoff ? { ...display.usage, autoCompactAt: null } : display.usage;
        return [{ agentId, threadId, usage, compaction: display.compaction }];
      })
      .slice(0, INPUT_LIMITS.agents * INPUT_LIMITS.agentTasks);
  }

  /** Runs a budget call and emits the error codes it reports, in order. */
  #budgeted<Result>(
    call: Effect.Effect<BudgetResult<Result>>,
    agentId: string | undefined,
    threadId: string,
  ): Effect.Effect<Result> {
    return call.pipe(
      Effect.map(({ result, errors }) => {
        for (const code of errors) this.#emitCode(code, agentId, threadId);
        return result;
      }),
    );
  }

  #emitCode(code: string, agentId: string | undefined, threadId: string): void {
    switch (code) {
      case "context_compaction_ineffective":
        this.#emitError(
          code,
          sourceText("error.backend.contextCompactionIneffective", {
            percent: String(this.#budget.usedPercent(threadId) ?? 0),
          }),
          agentId,
        );
        return;
      case "context_compaction_stopped":
        this.#emitError(code, sourceText("error.backend.contextCompactionStopped"), agentId);
        return;
      case "context_compaction_failed":
        this.#emitError(code, sourceText("error.backend.contextCompactionFailed"), agentId);
        return;
      case "context_compaction_timeout":
        this.#emitError(code, sourceText("error.backend.contextCompactionTimedOut"), agentId);
        return;
    }
  }

  observeUsage(
    threadId: string,
    usedTokens: number,
    windowTokens: number,
    nativeManaged: boolean,
    autoCompactAt: number | null,
    estimated = false,
    categories?: AgentContextCategoryUsage[],
  ): Effect.Effect<void> {
    return Effect.suspend(() =>
      this.#showUsage(threadId, usedTokens, windowTokens, nativeManaged, autoCompactAt, estimated, categories)
        ? this.#budgeted(
            this.#budget.observeUsage(threadId, { usedTokens, windowTokens, nativeManaged, autoCompactAt, estimated }),
            undefined,
            threadId,
          )
        : Effect.void,
    );
  }

  #showUsage(
    threadId: string,
    usedTokens: number,
    windowTokens: number,
    nativeManaged: boolean,
    autoCompactAt: number | null,
    estimated: boolean,
    categories: AgentContextCategoryUsage[] | undefined,
  ): boolean {
    if (!Number.isFinite(usedTokens) || usedTokens < 0 || !Number.isFinite(windowTokens) || windowTokens <= 0)
      return false;
    const display = this.#display.get(threadId) ?? { usage: null, compaction: null };
    const previous = display.usage;
    display.usage = {
      usedTokens,
      windowTokens,
      nativeManaged,
      autoCompactAt,
      estimated,
      ...(categories ? { categories } : {}),
    };
    if (display.compaction?.status === "running") this.#usageWhileCompacting.set(threadId, display.usage);
    const after = display.compaction?.status === "completed" && this.#awaitingPostCompaction.delete(threadId);
    if (after && display.compaction) display.compaction.afterTokens = usedTokens;
    this.#display.set(threadId, display);
    if (after || JSON.stringify(previous) !== JSON.stringify(display.usage)) this.#scheduleUsageChange();
    return true;
  }

  #scheduleUsageChange(): void {
    if (this.#isStopping()) return;
    this.#usageTimer ??= setTimeout(() => {
      this.#usageTimer = null;
      this.#changed();
    }, USAGE_CHANGE_DELAY_MS);
  }

  #emitChanged(): void {
    if (this.#usageTimer) clearTimeout(this.#usageTimer);
    this.#usageTimer = null;
    this.#changed();
  }

  observeCompaction(
    threadId: string,
    status: "running" | "completed" | "failed",
    tokenComparison: "context" | "none" = "context",
  ): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#showCompaction(threadId, status, tokenComparison);
      return this.#budgeted(this.#budget.observeCompaction(threadId, status, tokenComparison), undefined, threadId);
    });
  }

  /** The display part of `observeCompaction`: what the UI shows. The flags it changes live in the budget. */
  #showCompaction(
    threadId: string,
    status: "running" | "completed" | "failed",
    tokenComparison: "context" | "none" = "context",
  ): void {
    const display = this.#display.get(threadId) ?? { usage: null, compaction: null };
    if (status === "running" && display.compaction?.status === "running") return;
    if (status !== "completed") this.#usageWhileCompacting.delete(threadId);
    const previous =
      status === "running"
        ? display.compaction?.status === "running"
          ? display.compaction
          : null
        : display.compaction;
    const startedAt = previous ? previous.startedAt : Date.now();
    const expectedMs = this.#durations.get(threadId);
    const reason = previous ? previous.reason : this.#reasons.get(threadId);
    const compaction: NonNullable<typeof display.compaction> = {
      id: previous ? previous.id : randomUUID(),
      startedAt,
      status,
      ...(expectedMs === undefined ? {} : { expectedMs }),
      ...(reason === undefined ? {} : { reason }),
      ...(previous ?? {}),
    };
    compaction.status = status;
    display.compaction = compaction;
    const before = previous ? previous.beforeTokens : display.usage?.usedTokens;
    if (tokenComparison === "none") {
      delete compaction.beforeTokens;
      delete compaction.afterTokens;
    } else if (before !== undefined) compaction.beforeTokens = before;
    this.#awaitingPostCompaction.delete(threadId);
    if (tokenComparison === "context" && status === "completed" && compaction.afterTokens === undefined)
      this.#awaitingPostCompaction.add(threadId);
    if (status === "completed" && previous?.status === "running")
      this.#durations.set(threadId, Math.max(1, Date.now() - startedAt));
    this.#display.set(threadId, display);
    this.#emitChanged();
    if (status === "completed") this.#compacted(threadId);
  }

  abandonCompaction(threadId: string): Effect.Effect<void> {
    return Effect.suspend(() =>
      this.#display.get(threadId)?.compaction?.status === "running"
        ? this.observeCompaction(threadId, "failed")
        : Effect.void,
    );
  }

  beginTurn(threadId: string): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#awaitingPostCompaction.delete(threadId);
      this.#cacheExpiry.cancel(threadId);
      return this.#budgeted(this.#budget.beginTurn(threadId), undefined, threadId);
    });
  }

  threadIdle(agentId: string, threadId: string, client: AgentClient): void {
    if (!compactsInSession(client) || this.#budget.requested(threadId)) return;
    this.#cacheExpiry.idle(agentId, threadId, client.promptCacheTtlMs?.(threadId) ?? null);
  }

  requested(threadId: string): boolean {
    return this.#budget.requested(threadId);
  }

  mayDrain(agentId: string): boolean {
    return this.heldThreads(agentId).length === 0;
  }

  heldThreads(agentId: string): string[] {
    const held = new Set<string>(this.#budget.heldThreads(agentId));
    for (const [threadId, hold] of this.#refusals) if (hold.agentId === agentId) held.add(threadId);
    return [...held];
  }

  isCompactionTurn(threadId: string, turnId: string): boolean {
    return this.#budget.isCompactionTurn(threadId, turnId);
  }

  updateBudget(threadId: string, params: unknown, agentId?: string): Effect.Effect<void> {
    const usage = getRecord(params, "tokenUsage");
    const last = getRecord(usage, "last");
    const usedTokens = finiteNumberOrNull(last?.totalTokens);
    const contextWindow = finiteNumberOrNull(usage?.modelContextWindow);
    if (usedTokens === null || usedTokens < 0 || contextWindow === null || contextWindow <= 0) return Effect.void;
    return this.#budgeted(this.#budget.updateBudget(threadId, usedTokens, contextWindow), agentId, threadId);
  }

  retrying(threadId: string): Effect.Effect<boolean> {
    return this.#budgeted(this.#budget.retrying(threadId), undefined, threadId);
  }

  expectInput(threadId: string, characters: number): Effect.Effect<void> {
    return this.#budgeted(this.#budget.expectInput(threadId, characters), undefined, threadId);
  }

  repeatsCompaction(threadId: string): Effect.Effect<boolean> {
    return this.#budgeted(this.#budget.repeatsCompaction(threadId), undefined, threadId);
  }

  usedPercent(threadId: string): number | null {
    return this.#budget.usedPercent(threadId);
  }

  contextInputCharacters(threadId: string): number {
    return this.#budget.contextInputCharacters(threadId);
  }

  reserve(
    agentId: string,
    threadId: string,
    manual = false,
    turnId: string | null = null,
    reason?: AgentContextCompactionReason,
  ): Effect.Effect<boolean> {
    return Effect.gen({ self: this }, function* () {
      const agent = this.#store.list().find((candidate) => candidate.id === agentId);
      const client = agent ? this.#providers.clientForAgent(agent) : null;
      const reserved = yield* this.#budgeted(
        this.#budget.reserve({
          agentId,
          threadId,
          manual,
          turnId,
          hasReason: reason !== undefined,
          client: agent && client ? capsOf(client) : null,
          rotatesSession: client?.contextCompaction === "handoff" ? this.#rotatesSession(agentId, threadId) : false,
        }),
        agentId,
        threadId,
      );
      if (!reserved) return false;
      this.#holds.set(threadId, { agentId, client: null, turnId });
      if (reason) this.#reasons.set(threadId, reason);
      this.#showCompaction(threadId, "running");
      return true;
    });
  }

  dropReservation(agentId: string, threadId: string, turnId: string): Effect.Effect<void> {
    return Effect.suspend(() => {
      const compaction = this.#holds.get(threadId);
      return compaction?.turnId === turnId && compaction.agentId === agentId
        ? this.#abandon(agentId, threadId)
        : Effect.void;
    });
  }

  readonly request = Effect.fn("ContextCompaction.request")(function* (
    this: ContextCompaction,
    agentId: string,
    threadId: string,
  ) {
    const phase = this.#budget.phase(threadId);
    const generation = this.#budget.generation(threadId);
    const reservation = this.#holds.get(threadId);
    if (reservation) reservation.turnId = null;
    yield* this.#budgeted(this.#budget.clearHoldTurn(threadId), agentId, threadId);
    const agent = this.#store.list().find((candidate) => candidate.id === agentId);
    const client = agent ? this.#providers.clientForAgent(agent) : null;
    if (
      phase !== "requested" ||
      !agent ||
      !client ||
      !compactsWhenAsked(client, this.#reasons.get(threadId)) ||
      !this.#providers.isReady()
    ) {
      if (phase === "requested") yield* this.observeCompaction(threadId, "failed");
      yield* this.#release(agentId, threadId);
      return;
    }
    if (client.contextCompaction === "handoff") {
      yield* this.#rotate(agentId, threadId, client);
      return;
    }

    const hold: CompactionHold = { agentId, client, turnId: null };
    this.#holds.set(threadId, hold);
    const runsInRequest = client.contextCompaction === "request";
    const replaced = () => this.#holds.get(threadId) !== hold || this.#budget.generation(threadId) !== generation;

    yield* this.#loadSession(agentId, client, threadId)
      .pipe(
        Effect.flatMap((loaded) =>
          Effect.gen({ self: this }, function* () {
            if (replaced()) return false;
            if (!loaded) {
              yield* this.#budgeted(this.#budget.rememberUsed(threadId), agentId, threadId);
              yield* this.observeCompaction(threadId, "failed");
              yield* this.#release(agentId, threadId);
              this.#scheduleDrain(agentId);
              return false;
            }
            this.#armDeadline(agentId, threadId, client, runsInRequest ? this.#runTimeoutMs : this.#timeoutMs);
            yield* client.request(
              "thread/compact/start",
              runsInRequest ? { threadId, cwd: agentWorkingDirectory(agent) } : { threadId },
              decodeRecordResponse,
              runsInRequest ? this.#runTimeoutMs : undefined,
            );
            return true;
          }),
        ),
      )
      .pipe(toContextCompactionFailed)
      .pipe(
        Effect.tap((started) =>
          Effect.gen({ self: this }, function* () {
            if (started && client.contextCompaction === "request" && this.#budget.phase(threadId) === "requested") {
              yield* this.markCompacted(threadId);
              yield* this.finish(agentId, threadId, "completed");
              yield* this.#replayUsageWhileCompacting(threadId);
            }
          }),
        ),
        Effect.catch((failure) =>
          Effect.gen({ self: this }, function* () {
            const phaseNow = this.#budget.phase(threadId);
            if (phaseNow === "running" || phaseNow === "stopping") return;
            const current = this.#holds.get(threadId);
            if (current && current !== hold) return;
            yield* this.#budgeted(this.#budget.rememberUsed(threadId), agentId, threadId);
            this.#emitError("context_compaction_failed", failure.cause, agentId);
            if (phaseNow === "requested") yield* this.#countFailure(threadId, agentId);
            yield* this.observeCompaction(threadId, "failed");
            yield* this.#release(agentId, threadId);
            this.#scheduleDrain(agentId);
          }),
        ),
        Effect.onInterrupt(() =>
          Effect.gen({ self: this }, function* () {
            yield* this.observeCompaction(threadId, "failed");
            yield* this.#release(agentId, threadId);
            this.#scheduleDrain(agentId);
          }),
        ),
      );
  });

  #countFailure(threadId: string, agentId: string): Effect.Effect<void> {
    return this.#budgeted(this.#budget.countFailure(threadId), agentId, threadId);
  }

  #replayUsageWhileCompacting(threadId: string): Effect.Effect<void> {
    const usage = this.#usageWhileCompacting.get(threadId);
    this.#usageWhileCompacting.delete(threadId);
    if (!usage) return Effect.void;
    return this.observeUsage(
      threadId,
      usage.usedTokens,
      usage.windowTokens,
      usage.nativeManaged,
      usage.autoCompactAt,
      usage.estimated,
      usage.categories,
    );
  }

  claimTurn(agentId: string, threadId: string, turnId: string): Effect.Effect<boolean> {
    return Effect.gen({ self: this }, function* () {
      const claimed = yield* this.#budgeted(this.#budget.claimTurn(agentId, threadId, turnId), agentId, threadId);
      if (!claimed) return false;
      const client = this.#holds.get(threadId)?.client;
      if (client) this.#armDeadline(agentId, threadId, client, this.#runTimeoutMs);
      return true;
    });
  }

  providerRetried(agentId: string, threadId: string, turnId: string): boolean {
    if (!this.isCompactionTurn(threadId, turnId)) return false;
    const hold = this.#holds.get(threadId);
    if (
      this.#budget.phase(threadId) !== "running" ||
      hold?.agentId !== agentId ||
      !hold.client ||
      this.#retriedThreads.has(threadId)
    )
      return true;
    this.#retriedThreads.add(threadId);
    const deadline = this.#deadlines.get(threadId);
    if (deadline === undefined || deadline - Date.now() > this.#retryTimeoutMs)
      this.#armDeadline(agentId, threadId, hold.client, this.#retryTimeoutMs);
    this.#emitError("context_compaction_retrying", sourceText("error.backend.contextCompactionRetrying"), agentId, {
      provider: hold.client.provider,
      turnId,
      severity: "warning",
    });
    return true;
  }

  markCompacted(threadId: string): Effect.Effect<void> {
    return this.#budgeted(this.#budget.markCompacted(threadId), undefined, threadId);
  }

  finish(agentId: string, threadId: string, status: string): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      const completed = status === "completed";
      yield* this.#budgeted(this.#budget.finish(agentId, threadId, completed), agentId, threadId);
      this.#showCompaction(threadId, completed ? "completed" : "failed");
      this.#releaseLocal(agentId, threadId);
      this.#scheduleDrain(agentId);
    });
  }

  forgetThread(threadId: string): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#forgetThreadLocal(threadId);
      return this.#budgeted(this.#budget.forgetThread(threadId), undefined, threadId);
    });
  }

  #forgetThreadLocal(threadId: string): void {
    const displayed = this.#display.delete(threadId);
    this.#durations.delete(threadId);
    this.#awaitingPostCompaction.delete(threadId);
    this.#usageWhileCompacting.delete(threadId);
    this.#retriedThreads.delete(threadId);
    this.#cacheExpiry.cancel(threadId);
    if (displayed) this.#emitChanged();
    this.#clearTimer(threadId);
  }

  endThread(threadId: string): Effect.Effect<void> {
    return Effect.suspend(() => {
      const compaction = this.#holds.get(threadId);
      this.#holds.delete(threadId);
      this.#forgetThreadLocal(threadId);
      this.#endRefusal(threadId);
      if (compaction) this.#scheduleDrain(compaction.agentId);
      return this.#budgeted(this.#budget.endThread(threadId), undefined, threadId);
    });
  }

  forgetAgent(agentId: string): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#cacheExpiry.forgetAgent(agentId);
      for (const [threadId, compaction] of this.#holds)
        if (compaction.agentId === agentId) this.#holds.delete(threadId);
      for (const [threadId, hold] of this.#refusals) if (hold.agentId === agentId) this.#endRefusal(threadId, false);
      return this.#budget.forgetAgent(agentId).pipe(Effect.asVoid);
    });
  }

  holdForRefusal(agentId: string, threadId: string, client: AgentClient): void {
    this.#endRefusal(threadId, false);
    const timer = setTimeout(() => this.#endRefusal(threadId), this.#graceMs);
    timer.unref?.();
    this.#refusals.set(threadId, { agentId, client, timer });
  }

  threadTurnEnded(threadId: string): void {
    this.#endRefusal(threadId);
  }

  clientEnded(client: AgentClient): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      const ended = [...this.#holds].filter(([, compaction]) => compaction.client === client);
      for (const [threadId, compaction] of ended) yield* this.#abandon(compaction.agentId, threadId);
      for (const [threadId, hold] of this.#refusals) if (hold.client === client) this.#endRefusal(threadId);
    });
  }

  dispose(): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#cacheExpiry.dispose();
      this.#reasons.clear();
      if (this.#usageTimer) clearTimeout(this.#usageTimer);
      this.#usageTimer = null;
      for (const timer of this.#timers.values()) clearTimeout(timer);
      this.#timers.clear();
      this.#deadlines.clear();
      this.#retriedThreads.clear();
      this.#holds.clear();
      for (const hold of this.#refusals.values()) clearTimeout(hold.timer);
      this.#refusals.clear();
      this.#display.clear();
      this.#durations.clear();
      this.#awaitingPostCompaction.clear();
      this.#usageWhileCompacting.clear();
      return this.#budget.reset().pipe(Effect.asVoid);
    });
  }

  #stop(agentId: string, threadId: string, client: AgentClient, turnId: string): void {
    const generation = this.#budget.generation(threadId);
    if (generation === 0) return;
    const timer = setTimeout(() => Effect.runFork(this.#abandon(agentId, threadId)), this.#graceMs);
    timer.unref?.();
    this.#timers.set(threadId, timer);
    Effect.runFork(
      client
        .request("turn/interrupt", { threadId, turnId }, decodeRecordResponse)
        .pipe(
          Effect.catch(() =>
            Effect.suspend(() =>
              this.#budget.generation(threadId) === generation &&
              this.#budget.phase(threadId) === "stopping" &&
              this.#budget.isCompactionTurn(threadId, turnId)
                ? this.#abandon(agentId, threadId)
                : Effect.void,
            ),
          ),
        ),
    );
  }

  readonly #rotate = Effect.fn("ContextCompaction.rotate")(function* (
    this: ContextCompaction,
    agentId: string,
    threadId: string,
    client: AgentClient,
  ) {
    const compaction = this.#display.get(threadId)?.compaction;
    const compactedTokens = this.#budget.usedTokens(threadId);
    const next = yield* this.#rotateSession(agentId, client, threadId).pipe(
      Effect.catch((failure) =>
        Effect.gen({ self: this }, function* () {
          this.#emitError("context_compaction_failed", failure.cause, agentId);
          yield* this.#countFailure(threadId, agentId);
          return undefined;
        }),
      ),
    );
    if (next && compaction) {
      const { id, startedAt, expectedMs } = compaction;
      this.#display.set(next, {
        usage: null,
        compaction: { id, startedAt, status: "completed", ...(expectedMs === undefined ? {} : { expectedMs }) },
      });
    }
    if (next) yield* this.#budgeted(this.#budget.rotated(threadId, next, compactedTokens), agentId, next);
    if (this.#budget.phase(threadId) !== null) {
      yield* this.#budgeted(this.#budget.rememberUsed(threadId), agentId, threadId);
      yield* this.observeCompaction(threadId, "failed");
    }
    yield* this.#release(agentId, threadId);
    this.#emitChanged();
    this.#scheduleDrain(agentId);
  });

  #armDeadline(agentId: string, threadId: string, client: AgentClient, ms: number): void {
    this.#clearTimer(threadId);
    const timer = setTimeout(() => Effect.runFork(this.#deadlineExpired(agentId, threadId, client)), ms);
    timer.unref?.();
    this.#timers.set(threadId, timer);
    this.#deadlines.set(threadId, Date.now() + ms);
  }

  #deadlineExpired(agentId: string, threadId: string, client: AgentClient): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      const action = yield* this.#budgeted(this.#budget.deadlineExpired(agentId, threadId), agentId, threadId);
      if (action.action === "stop") this.#stop(agentId, threadId, client, action.turnId);
      else yield* this.#abandon(agentId, threadId);
    });
  }

  #abandon(agentId: string, threadId: string): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      this.#showCompaction(threadId, "failed");
      yield* this.#budgeted(this.#budget.abandon(agentId, threadId), agentId, threadId);
      this.#releaseLocal(agentId, threadId);
      this.#scheduleDrain(agentId);
    });
  }

  #endRefusal(threadId: string, drain = true): void {
    const hold = this.#refusals.get(threadId);
    if (!hold) return;
    clearTimeout(hold.timer);
    this.#refusals.delete(threadId);
    if (drain) this.#scheduleDrain(hold.agentId);
  }

  #release(agentId: string, threadId: string): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      yield* this.#budgeted(this.#budget.release(agentId, threadId), agentId, threadId);
      this.#releaseLocal(agentId, threadId);
    });
  }

  /** What `release` does outside the budget: timers, retry mark, reason, the hold that names the client. */
  #releaseLocal(agentId: string, threadId: string): void {
    this.#clearTimer(threadId);
    this.#retriedThreads.delete(threadId);
    this.#reasons.delete(threadId);
    if (this.#holds.get(threadId)?.agentId === agentId) this.#holds.delete(threadId);
  }

  #clearTimer(threadId: string): void {
    const timer = this.#timers.get(threadId);
    if (timer) clearTimeout(timer);
    this.#timers.delete(threadId);
    this.#deadlines.delete(threadId);
  }
}

class ContextCompactionFailed extends Schema.TaggedError<ContextCompactionFailed>()("ContextCompactionFailed", {
  cause: Schema.Defect(),
}) {}

const { rewrap: toContextCompactionFailed } = causeHelpers(ContextCompactionFailed);
