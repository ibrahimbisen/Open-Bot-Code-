// biome-ignore-all lint/plugin: the sidecar request is generic JSON in and out, like RustBridgeClient.request; the typed wrappers name the shapes the Rust fixtures pin.
// Adapter for the Rust agent runtime (crate codebot-runtime): the stateful PlanContinuation and ContextBudget,
// usage cost and usage collection, and the prompt text builders. Off unless CODEBOT_RUST_RUNTIME is set.
//
//   CODEBOT_RUST_CORE=1 CODEBOT_RUST_RUNTIME=1   (the sidecar must run: see flags.ts)
//
// Rust OWNS the plan chains and the context budgets while the flag is on: there is no per-call TypeScript fallback,
// because two copies of the state would drift. Decide once at start (`createRustRuntime` returns null when the flag
// is off or the sidecar is not ready) and use the TypeScript classes for the whole session in that case.
//
// Every call is async (the sidecar is another process). The TypeScript call sites are Effect code, so use
// `Effect.promise(() => rust.plan.consider(...))`. The list of call sites is in docs/rust-migration/status/p4-runtime.md.
import type { RustBridgeClient } from "./client";

const TRUE_VALUES = new Set(["1", "true", "on", "yes"]);

/** Off by default. */
export function rustRuntimeEnabled(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  return TRUE_VALUES.has((env.CODEBOT_RUST_RUNTIME ?? "").trim().toLowerCase());
}

export type RuntimeRpc = Pick<RustBridgeClient, "request">;

export interface PlanStep {
  text: string;
  status: "pending" | "inProgress" | "completed";
}
export interface PlanShape {
  steps: readonly PlanStep[];
}

export interface ConsiderParams {
  agentId: string;
  taskId: string | null;
  deliveryIds: readonly string[];
  plan: PlanShape | null;
  earlierPlan: PlanShape | null;
  answer?: string | undefined;
  finishCheck?: "no" | "allowed" | "only" | undefined;
  nextStep?: boolean | undefined;
}

export interface FailureParams {
  agentId: string;
  taskId: string | null;
  deliveryIds: readonly string[];
  plan: PlanShape | null;
  earlierPlan: PlanShape | null;
}

export type ContinuationKind = "plan" | "nextStep" | "finishCheck" | "compaction" | "providerExit";

/** Same shapes as the TypeScript `PlanContinuation` results. */
export type Considered =
  | { kind: ContinuationKind; current: number; limit: number }
  | { kind: "stopped" }
  | { kind: "check"; continuations: number; earlierGaps: string[] }
  | null;
/** What `afterFailedCompaction` and `afterProviderExit` answer: a continuation or nothing. */
export type AfterFailure = { kind: ContinuationKind; current: number; limit: number } | null;
export type AfterFinishCheck =
  | { kind: ContinuationKind; current: number; limit: number }
  | { kind: "limitReached" }
  | null;

export interface ClientCaps {
  mode: "events" | "request" | "handoff" | "native" | "none";
  compactsOnDemand?: boolean;
}

/** Budget calls answer with the result and the error codes this call emitted (the caller emits them). */
export interface BudgetReply<Result> {
  result: Result;
  errors: string[];
  /** The state of the thread the call named (and of `next` after `rotated`) that TypeScript reads synchronously. `null`: Rust knows nothing of it. */
  views?: Record<string, BudgetView | null>;
}

export interface BudgetView {
  phase: "idle" | "requested" | "running" | "stopping" | null;
  turnId: string | null;
  /** The agent that holds a compaction of this thread. */
  heldBy: string | null;
  usedTokens: number | null;
  usedPercent: number | null;
  inputCharacters: number;
  /** Identity of the budget object: changes when the budget is created again. */
  generation: number;
}

export interface UsageTokens {
  uncachedInput: number | null;
  cachedInput: number | null;
  cacheCreation: number | null;
  output: number | null;
}

export type UsageAction =
  | { op: "startTurn"; agentId: string; sessionId: string; turnId: string; provider: string; model: string }
  | { op: "reroute"; agentId: string; sessionId: string; turnId: string; model: string }
  | { op: "record"; record: Record<string, unknown> };

export interface InputItem {
  type: string;
  text?: string;
  [key: string]: unknown;
}

export type UsageGateEffect = { h: string; [key: string]: unknown };

/** `CodeBotToolResponse` as the Rust side builds it. */
export interface TaskToolResponse {
  success: true;
  contentItems: { type: "inputText"; text: string }[];
}

/** The gates that shape the tool catalog: advanced feature settings and the browser gate. */
export interface ToolGate {
  readonly features: Readonly<Record<string, boolean>>;
  readonly browser: boolean;
}

export type ConnectionEvent = "lost" | "restarted";

export class RustRuntime {
  readonly #rpc: RuntimeRpc;
  readonly #connectionListeners = new Set<(event: ConnectionEvent) => void>();
  #planLimit: number | null = null;

  constructor(rpc: RuntimeRpc) {
    this.#rpc = rpc;
  }

  /**
   * The sidecar went away (`lost`) or came back after a restart (`restarted`). The state Rust owned is gone: the ports that
   * keep a copy (`rustBudget`) reset it and their shadow to the same fresh state. `restarted` also re-runs `plan.init`
   * with the last limit, so the plan chains start empty again, like a restart of the TypeScript process.
   */
  onConnection(listener: (event: ConnectionEvent) => void): () => void {
    this.#connectionListeners.add(listener);
    return () => this.#connectionListeners.delete(listener);
  }

  connectionLost(): void {
    for (const listener of [...this.#connectionListeners]) listener("lost");
  }

  async restarted(): Promise<void> {
    for (const listener of [...this.#connectionListeners]) listener("restarted");
    if (this.#planLimit !== null) await this.plan.init(this.#planLimit);
  }

  async #call<Result>(method: string, params: Record<string, unknown> = {}): Promise<Result> {
    return await this.#rpc.request<Result>(`runtime:${method}`, params);
  }

  readonly plan = {
    /** Resets the chains. `limit` is the automatic continuation limit (agent-service uses 5). */
    init: (limit: number): Promise<null> => {
      this.#planLimit = limit;
      return this.#call("planContinuation.init", { limit });
    },
    consider: (input: ConsiderParams): Promise<Considered> => this.#call("planContinuation.consider", { ...input }),
    afterFinishCheck: (agentId: string, taskId: string | null, gap: string): Promise<AfterFinishCheck> =>
      this.#call("planContinuation.afterFinishCheck", { agentId, taskId, gap }),
    waitsForCheck: (agentId: string, taskId: string | null): Promise<boolean> =>
      this.#call("planContinuation.waitsForCheck", { agentId, taskId }),
    afterFailedCompaction: (input: FailureParams): Promise<AfterFailure> =>
      this.#call("planContinuation.afterFailedCompaction", { ...input }),
    afterProviderExit: (input: FailureParams): Promise<AfterFailure> =>
      this.#call("planContinuation.afterProviderExit", { ...input }),
    /** The prompt text of the continuation, or null (the chain ends). */
    claim: (
      agentId: string,
      taskId: string | null,
      deliveryId: string,
      othersQueued: boolean,
    ): Promise<string | null> => this.#call("planContinuation.claim", { agentId, taskId, deliveryId, othersQueued }),
    /** `cancel(agentId)` ends every lane of the agent; `cancel(agentId, taskId)` one lane (`null` = the chat lane). */
    cancel: (agentId: string, ...lane: [taskId?: string | null]): Promise<null> =>
      this.#call("planContinuation.cancel", lane.length === 0 ? { agentId } : { agentId, taskId: lane[0] ?? null }),
    dispose: (): Promise<null> => this.#call("planContinuation.dispose"),
  };

  readonly budget = {
    updateBudget: (threadId: string, usedTokens: number | null, contextWindow: number | null) =>
      this.#call<BudgetReply<null> & { phase?: string; pending?: boolean }>("contextBudget.updateBudget", {
        threadId,
        usedTokens,
        contextWindow,
      }),
    observeUsage: (
      threadId: string,
      usage: {
        usedTokens: number;
        windowTokens: number;
        nativeManaged?: boolean;
        autoCompactAt?: number;
        estimated?: boolean;
      },
    ) => this.#call<BudgetReply<null>>("contextBudget.observeUsage", { threadId, ...usage }),
    observeCompaction: (threadId: string, status: "running" | "completed" | "failed", comparison: "context" | "none") =>
      this.#call<BudgetReply<null>>("contextBudget.observeCompaction", { threadId, status, comparison }),
    abandonCompaction: (threadId: string) =>
      this.#call<BudgetReply<null>>("contextBudget.abandonCompaction", { threadId }),
    beginTurn: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.beginTurn", { threadId }),
    retrying: (threadId: string) => this.#call<BudgetReply<boolean>>("contextBudget.retrying", { threadId }),
    expectInput: (threadId: string, characters: number) =>
      this.#call<BudgetReply<null>>("contextBudget.expectInput", { threadId, characters }),
    repeatsCompaction: (threadId: string) =>
      this.#call<BudgetReply<boolean>>("contextBudget.repeatsCompaction", { threadId }),
    usedPercent: (threadId: string) =>
      this.#call<BudgetReply<number | null>>("contextBudget.usedPercent", { threadId }),
    contextInputCharacters: (threadId: string) =>
      this.#call<BudgetReply<number>>("contextBudget.contextInputCharacters", { threadId }),
    /** `client`: `{ mode: client.contextCompaction, compactsOnDemand: client.compactsOnDemand }`, or omit when the agent has no client. */
    reserve: (args: {
      agentId: string;
      threadId: string;
      manual: boolean;
      turnId: string | null;
      hasReason: boolean;
      client?: ClientCaps;
      rotatesSession: boolean;
    }) => this.#call<BudgetReply<boolean>>("contextBudget.reserve", { ...args }),
    dropReservation: (agentId: string, threadId: string, turnId: string) =>
      this.#call<BudgetReply<null>>("contextBudget.dropReservation", { agentId, threadId, turnId }),
    claimTurn: (agentId: string, threadId: string, turnId: string) =>
      this.#call<BudgetReply<boolean>>("contextBudget.claimTurn", { agentId, threadId, turnId }),
    isCompactionTurn: (threadId: string, turnId: string) =>
      this.#call<BudgetReply<boolean>>("contextBudget.isCompactionTurn", { threadId, turnId }),
    markCompacted: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.markCompacted", { threadId }),
    finish: (agentId: string, threadId: string, completed: boolean) =>
      this.#call<BudgetReply<null>>("contextBudget.finish", { agentId, threadId, completed }),
    /** The deadline timer stays in TypeScript: when it fires, ask Rust what to do. */
    deadlineExpired: (agentId: string, threadId: string) =>
      this.#call<BudgetReply<{ action: "stop"; turnId: string } | { action: "abandon" }>>(
        "contextBudget.deadlineExpired",
        {
          agentId,
          threadId,
        },
      ),
    abandon: (agentId: string, threadId: string) =>
      this.#call<BudgetReply<null>>("contextBudget.abandon", { agentId, threadId }),
    replayUsageWhileCompacting: (threadId: string) =>
      this.#call<BudgetReply<null>>("contextBudget.replayUsageWhileCompacting", { threadId }),
    forgetThread: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.forgetThread", { threadId }),
    endThread: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.endThread", { threadId }),
    /** The result lists the threads whose compaction hold was dropped. */
    forgetAgent: (agentId: string) => this.#call<BudgetReply<string[]>>("contextBudget.forgetAgent", { agentId }),
    release: (agentId: string, threadId: string) =>
      this.#call<BudgetReply<null>>("contextBudget.release", { agentId, threadId }),
    countFailure: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.countFailure", { threadId }),
    /** `budget.lastCompactedTokens = budget.usedTokens`. */
    rememberUsed: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.rememberUsed", { threadId }),
    clearHoldTurn: (threadId: string) => this.#call<BudgetReply<null>>("contextBudget.clearHoldTurn", { threadId }),
    /** Handoff: the session moved from `threadId` to `next`. */
    rotated: (threadId: string, next: string, compactedTokens: number | null) =>
      this.#call<BudgetReply<null>>("contextBudget.rotated", { threadId, next, compactedTokens }),
    /** Forget every thread (the service is disposed). */
    reset: () => this.#call<BudgetReply<null>>("contextBudget.reset", {}),
    heldThreads: (agentId: string) => this.#call<BudgetReply<string[]>>("contextBudget.heldThreads", { agentId }),
    requested: (threadId: string) => this.#call<BudgetReply<boolean>>("contextBudget.requested", { threadId }),
  };

  /** Pure queue helpers. `turnSlotsMayStart` takes one snapshot of the lanes; the caller reads the live state. */
  readonly queues = {
    turnSlotsMayStart: (snapshot: {
      limit: number | null;
      lanes: readonly string[];
      running: readonly string[];
      waiting: readonly string[];
      heads: Readonly<Record<string, { user: boolean; createdAt: string } | null>>;
      lane: string;
    }): Promise<boolean> => this.#call("queues.turnSlotsMayStart", { ...snapshot }),
    steerNoteFor: (provider: string, senderKind: "user" | "agent" | "routine", text: string): Promise<string | null> =>
      this.#call("queues.steerNoteFor", { provider, senderKind, text }),
  };

  /** Pure parts of agent-waits; the store and the mailbox stay with the caller (see crates/runtime/src/waits.rs). */
  readonly waits = {
    wokenPromptText: (waits: readonly { id: string; createdAt: string; note: string; requestText: string }[]) =>
      this.#call<string | null>("waits.wokenPromptText", { waits }),
    wakeForRun: (input: {
      waitId: string | null;
      runTaskId: string | null;
      candidates: readonly {
        id: string;
        wakePending: boolean;
        requestKnown: boolean;
        taskId: string | null;
      }[];
      taskIsSide: Readonly<Record<string, boolean>>;
    }) =>
      this.#call<{ inRun: string[]; inRequestChats: [string | null, string[]][] }>("waits.wakeForRun", { ...input }),
    awaitEventResult: (input: {
      wait: { id: string; routineId: string | null };
      openWaits: number;
      limit: number;
      waits?: readonly unknown[];
      limitError?: string | null;
    }) => this.#call<{ success: boolean; text: string }>("waits.awaitEventResult", { ...input }),
    listResult: (agentId: string, limit: number, waits: readonly unknown[]) =>
      this.#call<{ success: boolean; text: string }>("waits.listResult", { agentId, limit, waits }),
    closeResult: (waitId: string, closed: boolean) =>
      this.#call<{ success: boolean; text: string }>("waits.closeResult", { waitId, closed }),
  };

  /** Pure helpers of agent-tasks (see crates/runtime/src/tasks.rs). `task` is an AgentThreadRecord. */
  readonly tasks = {
    branchTitle: (sourceTitle: string, titles: readonly string[]): Promise<string> =>
      this.#call("tasks.branchTitle", { sourceTitle, titles }),
    taskReportText: (task: { title: string; error: string | null }, status: string, answer: string | null) =>
      this.#call<string>("tasks.taskReportText", { task, status, answer }),
    cutAnswer: (answer: string): Promise<string> => this.#call("tasks.cutAnswer", { answer }),
    taskTitle: (text: string): Promise<string> => this.#call("tasks.taskTitle", { text }),
    startedTaskResult: (task: { taskId: string; title: string }, waiting: readonly string[]) =>
      this.#call<TaskToolResponse>("tasks.startedTaskResult", { task, waiting }),
    messagedTaskResult: (task: { taskId: string; title: string }, running: boolean) =>
      this.#call<TaskToolResponse>("tasks.messagedTaskResult", { task, running }),
    publicHold: (reason: string | null): Promise<string | null> => this.#call("tasks.publicHold", { reason }),
    isStartedTask: (task: { origin: string; routineId: string | null; branch: unknown | null }): Promise<boolean> =>
      this.#call("tasks.isStartedTask", { task }),
    runPages: <M>(messages: readonly M[]): Promise<M[]> => this.#call("tasks.runPages", { messages }),
    branchFiles: <A>(messages: readonly { attachments?: readonly A[]; voiceRecording?: A | null }[]): Promise<A[]> =>
      this.#call("tasks.branchFiles", { messages }),
  };

  /**
   * `UsageLimitGate` with an injected clock (see crates/runtime/src/usage_limit_gate.rs). Every call can carry `agents`
   * (what the store lists) and `now` (ms). Answers `{ effects, result }`: apply `effects` (snapshot, drain, held,
   * released, emit, read) in order; a `read` effect is answered with `readDone({ id, usage })`.
   */
  readonly usageLimitGate = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) =>
      this.#call<{ effects: UsageGateEffect[]; result: R }>(`usageLimitGate.${name}`, params),
  };

  /** `RoutineStartRetry` with an injected clock (crates/runtime/src/start_retry.rs): answers `{ retries, result }`. */
  readonly startRetry = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) =>
      this.#call<{ retries: { deliveryId: string; agentId: string; provider: string }[]; result: R }>(
        `startRetry.${name}`,
        params,
      ),
  };

  /** Quiet-run rules of routine-quiet-runs.ts (crates/runtime/src/quiet_runs.rs). `name` is the TS function name. */
  readonly quietRuns = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) => this.#call<R>(`quietRuns.${name}`, params),
    settleRoutineTurn: <S>(snapshot: S, turnId: string, noUpdateCalled: boolean, provider?: string) =>
      this.#call<{ result: boolean; snapshot: S }>("quietRuns.settleQuietRoutineTurn", {
        snapshot,
        turnId,
        noUpdateCalled,
        ...(provider === undefined ? {} : { provider }),
      }),
  };

  /** Tool-schema helpers (crates/runtime/src/schemas.rs): `compact` is the post-zod half of `advertisedJsonSchema`. */
  readonly schemas = {
    compact: <S>(schema: S): Promise<S | null> => this.#call("schemas.compact", { schema }),
    withSchemaTypes: <A extends Record<string, unknown>>(args: A, schema: Record<string, unknown>): Promise<A> =>
      this.#call("schemas.withSchemaTypes", { args, schema }),
    nullStructuredItemPaths: (args: Record<string, unknown>, schema: Record<string, unknown>): Promise<string[]> =>
      this.#call("schemas.nullStructuredItemPaths", { args, schema }),
  };

  /** Tool catalog gating, discovery and deferred calls of tool-catalog.ts (crates/runtime/src/tool_catalog.rs). Not wired in TS. */
  readonly toolCatalog = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) => this.#call<R>(`toolCatalog.${name}`, params),
    discoverTools: <R = unknown>(
      gate: ToolGate,
      provider: string,
      params: unknown,
    ): Promise<{ ok: R } | { error: string; names: string[] | null }> =>
      this.#call("toolCatalog.discoverTools", { gate, provider, params }),
    resolveDeferredTool: <R = unknown>(gate: ToolGate, provider: string, params: unknown): Promise<R | null> =>
      this.#call("toolCatalog.resolveDeferredTool", { gate, provider, params }),
  } as const;

  /** Item analysis of thread-items.ts and trace-step-facts.ts (crates/runtime/src/thread_items.rs). Not wired in TS. */
  readonly threadItems = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) => this.#call<R>(`threadItems.${name}`, params),
    toolProgressText: (item: unknown, completed: boolean, home: string): Promise<string | null> =>
      this.#call("threadItems.toolProgressText", { item, completed, home }),
    traceStepFacts: <R = unknown>(item: unknown, filePaths: readonly unknown[] = []): Promise<R> =>
      this.#call("threadItems.traceStepFacts", { item, filePaths }),
  } as const;

  /** `sortConversationMessages` (crates/runtime/src/conversation_order.rs). Not wired in TS. */
  readonly conversationOrder = {
    sort: <M = unknown>(messages: readonly M[]): Promise<M[]> => this.#call("conversationOrder.sort", { messages }),
  } as const;

  /** Step detail capping of turn-step-details.ts and line-diff.ts (crates/runtime/src/step_details.rs). Not wired in TS. */
  readonly stepDetails = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) => this.#call<R>(`stepDetails.${name}`, params),
    lineDiff: (before: string, after: string): Promise<string> => this.#call("stepDetails.lineDiff", { before, after }),
    stepDetail: <R = unknown>(
      stepId: string,
      item: unknown,
      activity: string,
      started: unknown,
      filePaths: readonly unknown[] = [],
    ): Promise<R> => this.#call("stepDetails.stepDetail", { stepId, item, activity, started: started ?? null, filePaths }),
  } as const;

  /** Provider error classifiers of thread-items.ts (crates/runtime/src/provider_errors.rs). Not wired in TS. */
  readonly providerErrors = {
    call: <R = unknown>(name: string, params: Record<string, unknown>) => this.#call<R>(`providerErrors.${name}`, params),
    refusedSessionFailure: (provider: string, message: string, contextWindow?: number | null): Promise<string | null> =>
      this.#call("providerErrors.refusedSessionFailure", { provider, message, contextWindow: contextWindow ?? null }),
    isNonActionableCodexWarning: (message: string): Promise<boolean> =>
      this.#call("providerErrors.isNonActionableCodexWarning", { message }),
    classifyFailure: (message: string): Promise<string> => this.#call("providerErrors.classifyFailure", { message }),
  } as const;

  /** Pure helpers of routine-scheduler.ts (crates/runtime/src/routine_scheduler.rs). Not wired in TS. */
  readonly scheduler = {
    queuedRunReason: (hold: string): Promise<string> => this.#call("scheduler.queuedRunReason", { hold }),
    waitWakeKey: (runDeliveryId: string, taskId: string | null): Promise<string> =>
      this.#call("scheduler.waitWakeKey", { runDeliveryId, taskId }),
    skippedRuns: <R = unknown>(scheduledFor: string, missed: { count: number; until?: string }): Promise<R> =>
      this.#call("scheduler.skippedRuns", { scheduledFor, missed }),
    idempotencyKey: (run: { id: string; triggerId?: string | null; scheduledFor: string }): Promise<string> =>
      this.#call("scheduler.idempotencyKey", { run }),
    routineStatusForDelivery: (status: string, error: string | null): Promise<string | null> =>
      this.#call("scheduler.routineStatusForDelivery", { status, error }),
    failedRunReason: (error: string | null, current: { status: string; error: string | null }): Promise<string | null> =>
      this.#call("scheduler.failedRunReason", { error, current }),
  } as const;

  /** Memory review prompt of memory-review-prompt.ts (crates/runtime/src/memory_review.rs). Pure, not wired in TS. */
  readonly memory = {
    memoryReviewPrompt: (input: {
      agent: unknown;
      base: unknown;
      messages: readonly unknown[];
      skillInput?: unknown;
      browsing?: readonly unknown[];
    }): Promise<string> =>
      this.#call("memory.memoryReviewPrompt", {
        ...input,
        skillInput: input.skillInput ?? null,
        browsing: input.browsing ?? [],
      }),
    acceptedSuggestion: <R = unknown>(
      suggestion: unknown,
      skills: readonly unknown[],
      canCreate: boolean,
    ): Promise<R | null> =>
      this.#call("memory.acceptedSuggestion", { suggestion: suggestion ?? null, skills, canCreate }),
    chatTranscript: <R = unknown>(agentName: string, messages: readonly unknown[], budget?: number): Promise<R> =>
      this.#call("memory.chatTranscript", { agentName, messages, budget: budget ?? null }),
    workSteps: <R = unknown>(messages: readonly unknown[]): Promise<R> => this.#call("memory.workSteps", { messages }),
  } as const;

  /** Secret redaction of packages/logging (crates/runtime/src/redaction.rs). The service keeps the registered secrets. */
  readonly redaction = {
    registerSecretValues: (values: readonly string[], allowShort = false): Promise<null> =>
      this.#call("redaction.registerSecretValues", { values, allowShort }),
    registerPublicValues: (values: readonly string[]): Promise<null> =>
      this.#call("redaction.registerPublicValues", { values }),
    redactText: (text: string): Promise<string> => this.#call("redaction.redactText", { text }),
    redactSecrets: (text: string): Promise<string> => this.#call("redaction.redactSecrets", { text }),
    containsSecret: (text: string): Promise<boolean> => this.#call("redaction.containsSecret", { text }),
    redactPostText: (text: string): Promise<string> => this.#call("redaction.redactPostText", { text }),
    redactValue: <V>(value: V): Promise<V> => this.#call("redaction.redactValue", { value }),
    toSecretSafeValue: <V>(value: V): Promise<V> => this.#call("redaction.toSecretSafeValue", { value }),
  };

  /** The status line of a thread item (step-labels.ts), redacted by the service. */
  readonly stepLabels = {
    stepLabel: (item: Record<string, unknown>, home: string): Promise<string | null> =>
      this.#call("stepLabels.stepLabel", { item, home }),
  };

  readonly usage = {
    estimateCost: (args: {
      provider: string;
      model: string;
      tokens: UsageTokens;
      lastRequestInputTokens?: number | null;
      smallestRequestInputTokens?: number | null;
      at: string;
    }): Promise<{ cost: number | null; basis: string | null }> => this.#call("usage.estimateCost", { ...args }),
    inputPrice: (provider: string, model: string): Promise<number | null> =>
      this.#call("usage.inputPrice", { provider, model }),
    /**
     * `collectProviderUsage` without the store: the caller applies the returned actions to its `AgentUsage`.
     * `turnModel` is `usage.turnModel(agentId, sessionId, turnId)` of the store, `accountCoversModel` is
     * `accountUsageCoversModel("opencode", turnModel ?? agent.model)`, `keyOnlyProvider` is `isKeyOnlyProvider(provider)`.
     */
    collect: async (args: {
      agent: { id: string; model: string };
      session: { id: string; provider: string; createdAt: string };
      method: string;
      params: unknown;
      turnModel: string | null;
      collectionStartedAt: string;
      accountCoversModel: boolean;
      keyOnlyProvider: boolean;
    }): Promise<UsageAction[]> => (await this.#call<{ actions: UsageAction[] }>("usage.collect", { ...args })).actions,
  };

  readonly text = {
    finishCheckPrompt: (input: Record<string, unknown>): Promise<string> => this.#call("text.finishCheckPrompt", input),
    finishCheckGap: (result: { verdict: string; missing?: string | null }): Promise<string | null> =>
      this.#call("text.finishCheckGap", { ...result }),
    steerNote: (sender: "user" | "teammate"): Promise<string> => this.#call("text.steerNote", { sender }),
    /** Leave `delivered` out for "never delivered" (undefined); `null` means "delivered: no section". */
    sectionTeammatesUpdate: (current: unknown, ...delivered: [unknown?]): Promise<string | null> =>
      this.#call(
        "text.sectionTeammatesUpdate",
        delivered.length === 0 ? { current } : { current, delivered: delivered[0] },
      ),
    savedLoginsUpdate: (delivered: boolean | undefined, current: boolean): Promise<string | null> =>
      this.#call("text.savedLoginsUpdate", delivered === undefined ? { current } : { current, delivered }),
    isTurnContextBlock: (text: string): Promise<boolean> => this.#call("text.isTurnContextBlock", { text }),
    withoutTurnContext: (text: string): Promise<string> => this.#call("text.withoutTurnContext", { text }),
    teammatePrompts: (
      prompt: string,
    ): Promise<
      {
        senderAgentId: string;
        messageId: string;
        replyToMessageId: string | null;
        expectsReply: boolean;
        text: string;
      }[]
    > => this.#call("text.teammatePrompts", { prompt }),
    restartedResultInput: (
      input: readonly InputItem[],
      restarted: { routine: boolean; result: boolean },
    ): Promise<InputItem[]> => this.#call("text.restartedResultInput", { input, ...restarted }),
    combinedPromptInput: (
      inputs: readonly (readonly InputItem[])[],
      unanswered: readonly string[],
      agentNames: Readonly<Record<string, string>>,
      stillWorking: readonly string[],
    ): Promise<InputItem[]> => this.#call("text.combinedPromptInput", { inputs, unanswered, agentNames, stillWorking }),
    taskReportFraming: (taskId: string, report: unknown, waiting: readonly string[]): Promise<string[]> =>
      this.#call("text.taskReportFraming", { taskId, report, waiting }),
    skippedRoutineRunsNote: (skipped: unknown, limit: number): Promise<string> =>
      this.#call("text.skippedRoutineRunsNote", { skipped, limit }),
    messageIds: (
      threadId: string,
      turnId: string,
      callId: string,
    ): Promise<{ attachments: string; visualReply: string; backdrop: string }> =>
      this.#call("text.messageIds", { threadId, turnId, callId }),
    visualReplyFileName: (title: string): Promise<string> => this.#call("text.visualReplyFileName", { title }),
    toolGuidance: (namespace: string, tool: string, passwordVault = true): Promise<string[]> =>
      this.#call("text.toolGuidance", { namespace, tool, passwordVault }),
    deferredNote: (kind: "default" | "codex" | "opencode" | "antigravity"): Promise<string> =>
      this.#call("text.deferredNote", { kind }),
    /**
     * `deliveryPromptInput`. `resolved` holds what the TypeScript helpers compute (display text with tags and
     * attachments, woken waits, local time, skill suggestion, tagged agent ids, redacted progress); see crates/runtime/src/delivery.rs.
     */
    deliveryPromptInput: (input: {
      context: Record<string, unknown>;
      sources: Record<string, unknown>;
      resolved: Record<string, unknown>;
    }): Promise<InputItem[]> => this.#call("text.deliveryPromptInput", input),
    liveVoicePrompt: (voice: { request: string; heard: readonly { role: string; text: string }[] }): Promise<string> =>
      this.#call("text.liveVoicePrompt", { ...voice }),
    /** `developerInstructions`; `env` holds what the app computes (browser gate, project, folders, lock, memory lines, ...); see crates/runtime/src/developer.rs. */
    developerInstructions: (input: {
      agent: Record<string, unknown>;
      sharedRoot: string;
      agentDefaults: Record<string, unknown>;
      options: Record<string, unknown>;
      env: Record<string, unknown>;
    }): Promise<string> => this.#call("text.developerInstructions", input),
    /** `hidden`: the codebot tools that `toolHiddenByAdvancedFeature` hides now. */
    toolCatalogNames: (provider: string, browserAllowed: boolean, hidden: readonly string[]): Promise<string> =>
      this.#call("text.toolCatalogNames", { provider, browserAllowed, hidden }),
  };
}

/**
 * The runtime for this process, or null when the flag is off or the sidecar is not ready.
 * Call once at start; keep the answer for the whole session (see the note at the top).
 */
export function createRustRuntime(
  client:
    | (RuntimeRpc & { readonly status: string; onStatus?: (listener: (status: string) => void) => unknown })
    | null
    | undefined,
  env: Readonly<Record<string, string | undefined>> = process.env,
): RustRuntime | null {
  if (!rustRuntimeEnabled(env) || !client || client.status !== "ready") return null;
  const runtime = new RustRuntime(client);
  // After the first `ready`: any other status is a lost sidecar, the next `ready` is a restart (state is empty again).
  let lost = false;
  client.onStatus?.((status) => {
    if (status === "ready") {
      if (!lost) return;
      lost = false;
      void runtime.restarted().catch(() => undefined);
    } else if (!lost) {
      lost = true;
      runtime.connectionLost();
    }
  });
  return runtime;
}
