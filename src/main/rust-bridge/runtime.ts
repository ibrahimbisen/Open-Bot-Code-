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

/**
 * The named parts of `CODEBOT_RUST_RUNTIME` (opt-in, all off by default). Each one moves one more piece of the agent
 * brain to Rust; the TypeScript code stays the fallback.
 *
 * - `turns`: the Rust turn engine owns turns (`src/backend/agent/rust-turn-route.ts`).
 * - `channels`: with `turns`, also channel and messaging-lane turns (otherwise they stay on the TypeScript loop).
 */
export const RUNTIME_PARTS = ["turns", "channels", "data"] as const;
export type RuntimePart = (typeof RUNTIME_PARTS)[number];

/**
 * The parts of `CODEBOT_RUST_RUNTIME`, a comma list. `1` (or true/on/yes) turns on the parts that are complete (plan
 * chains, context budgets, text builders). Named parts (`RUNTIME_PARTS`) are opt-in on top of that; a named part alone
 * implies the base parts.
 */
function runtimeParts(env: Readonly<Record<string, string | undefined>>): Set<string> {
  return new Set(
    (env.CODEBOT_RUST_RUNTIME ?? "")
      .split(",")
      .map((part) => part.trim().toLowerCase())
      .filter((part) => part !== ""),
  );
}

/** The named parts that `CODEBOT_RUST_RUNTIME` turns on. */
export function rustRuntimeParts(env: Readonly<Record<string, string | undefined>> = process.env): Set<RuntimePart> {
  const named = runtimeParts(env);
  return new Set(RUNTIME_PARTS.filter((part) => named.has(part.toLowerCase())));
}

/** Off by default. */
export function rustRuntimeEnabled(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  const parts = runtimeParts(env);
  return [...parts].some((part) => TRUE_VALUES.has(part)) || rustRuntimeParts(env).size > 0;
}

/** `CODEBOT_RUST_RUNTIME` names `turns` (for example `1,turns`). Off by default. */
export function rustRuntimeTurns(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  return rustRuntimeParts(env).has("turns");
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

/** One call of a Rust engine to an app port (event `runtime:host.call`), answered with `runtime:host.reply`. */
export interface HostCall {
  id: number;
  /** Which object family answers: `turns`, `boot`, `threads`, `drain`. */
  scope: string;
  /** The engine request the call belongs to (the `ctx` the app sent with it), or null. */
  ctx: string | null;
  /** `dep.method` exactly as the TypeScript class calls its dependency. */
  name: string;
  args: unknown[];
}

export type HostScopeHandler = (call: HostCall) => unknown;

export interface RunningTurnView {
  agentId: string;
  threadId: string;
  clientId: string;
  startedAt: number;
}

export interface TurnTimingView {
  queueWaitMs: number | null;
  startMs: number | null;
  providerStartMs: number | null;
  firstOutputMs: number | null;
}

/** What the turn engine sends with each reply: only the sections that changed since its last reply. */
export interface TurnProbe {
  running?: Record<string, RunningTurnView>;
  completing?: string[];
  ended?: string[];
  failed?: [string, string][];
  lastEventAt?: Record<string, number>;
  waiting?: Record<string, { agentId: string; clientId: string; since: number }>;
  timings?: Record<string, TurnTimingView>;
  /** Each running turn as the TypeScript loop would keep it (`TurnLifecycle.adoptTurn`, with `running.client` as
   * `{$client, provider}`): what a hand-over carries. */
  states?: Record<string, { turnId: string; running: Record<string, unknown> & { client: { $client: string } } } & Record<string, unknown>>;
  subagents?: { agentId: string; turnId: string; running: number; since: number }[];
  /** `AgentBackgroundProcess` values. */
  processes?: unknown[];
  /** Codex child thread -> the turn that started it. */
  codexChildren?: Record<string, { agentId: string; threadId: string; turnId: string }>;
  /** Codex child thread -> its running turn and client. */
  codexChildTurns?: Record<string, { turnId: string; clientId: string }>;
  /** The turns whose completion waits for a finish check. */
  checks?: string[];
  /** The turns for which `quietChannelTurn` is true. */
  quietChannel?: string[];
  /** `channelNote`: the narration messages of each turn that are its result. */
  channelNotes?: Record<string, string[]>;
}

/** A finish check the turn loop started (`hooks.checkFinish(agentId, input)`): the app runs it and reports its end with
 * `turns.finishCheckDone`. */
export interface StartedCheck {
  turnId: string;
  agentId: string;
  input: unknown;
}

/** Reply of every engine request (`runtime:turns.*`, `boot.*`, `threads.*`, `drain.*`). */
export type EngineReply<Result = unknown> = (
  | { status: "ok"; result: Result }
  | { status: "unsupported"; reason: string }
  | { status: "failed"; message: string }
) & {
  probe?: TurnProbe | null;
  /** Turns only: the number of the probe. A section of an older probe than the one the app has is out of date (a reply
   * can arrive after a newer `runtime:turns.changed` event). */
  probeSeq?: number;
  /** Turns only: the finish checks this request started. */
  checks?: StartedCheck[];
  /** Host calls whose failure the ported code could not see (written-back snapshots, flushed UI events). */
  quietFailures?: string[];
  /** Drain only: forks of the scheduler that the app runs. */
  actions?: DrainAction[];
};

export type DrainAction =
  | { kind: "settleStaleTurn"; agentId: string; threadId: string; turnId: string; channelLane: string | null }
  | { kind: "recoverOrphans"; agentId: string };

/** The `AgentClient` that sent a provider event, as the turn engine needs it. */
export interface EngineSource {
  id: string;
  provider: string;
  contextCompaction?: string | null;
  compactsOnDemand?: boolean;
  compactsItself?: boolean;
  modelAddressVariable?: string | null;
  hasContextWindow?: boolean;
  wakesAfterBackgroundWork?: boolean;
  wakesAfterLostWork?: boolean;
}

export interface RuntimeEvents {
  onEvent(listener: (event: string, payload: unknown) => void): () => void;
}

/** The `runtime:attention.*` methods (crates/runtime/src/attention_prompts.rs). */
export type AttentionMethod =
  "planApprovalQuestion" |
  "promptQuestions" |
  "promptQuestionsProblem" |
  "validPromptQuestions" |
  "questionPromptText" |
  "promptResolution" |
  "commandText" |
  "elicitationFieldQuestions" |
  "mcpElicitationQuestions" |
  "declinedMcpElicitationText" |
  "codexAppNeedsAutoReview" |
  "mcpToolCallConsent" |
  "mcpElicitationResult" |
  "elicitationValue" |
  "secretElicitationField" |
  "dynamicPromptResult" |
  "detachedPromptResult" |
  "lateAnswerText" |
  "vaultLateAnswerText" |
  "expiredPromptResult" |
  "userMessagePromptResult" |
  "uiBlockPromptResult" |
  "apiKeyPromptResult" |
  "vaultPromptResult" |
  "browserTakeoverLateNotes" |
  "browserTakeoverResult" |
  "browserTakeoverWaitingResult" |
  "browserTakeoverReleasedResult" |
  "browserTakeoverExpiredResult" |
  "browserUserControlResult" |
  "browserTakeoverError" |
  "approvalPermissions" |
  "decodeSharedLocationAnswer" |
  "locationPromptResult" |
  "compactRuntimeQuestion" |
  "compactRuntimeApproval";

/** Why the turn engine sent `runtime:turns.changed`: a loop timer fired, a finish-check poll or deadline changed a turn,
 * or the state after an operation goes ahead of the effects that announce it. */
export interface TurnsChanged {
  cause: "timer" | "check" | "probe";
  reply?: EngineReply;
  error?: string;
}

/** A drain timer fired on the sidecar (`runtime:drain.changed`): the reply of its `fireTimer` (run the `actions`), or the
 * error. */
export interface DrainChanged {
  cause: "timer";
  reply?: EngineReply;
  error?: string;
}

function isDrainChanged(payload: unknown): payload is DrainChanged {
  return typeof payload === "object" && payload !== null && "cause" in payload && payload.cause === "timer";
}

/** The requests of the drain engine (`runtime:drain.<method>`, `crates/runtime/src/host_ports/engines.rs`). Each takes
 * `now` (ms, the app's clock; else the sidecar's), runs the lanes it scheduled before it answers, and answers with the
 * scheduler's `actions`. `init {nativePlan?}` starts a new scheduler. */
export type DrainMethod =
  | "init"
  | "mayDrain"
  | "ownChatHold"
  | "taskHold"
  | "channelTurnLimit"
  | "channelTurnFull"
  | "messagingTurnActive"
  | "awaitsEndpointReload"
  | "scheduleDrain"
  | "scheduleDrains"
  | "retrySlotWaiters"
  | "holdSessionSettings"
  | "holdsSessionSettings"
  | "releaseSessionSettings"
  | "forgetAgent"
  | "drainAgent"
  | "runScheduled"
  | "finishSettlingTurn"
  | "finishRecovery"
  | "markRequeuedAtLimit"
  | "drainCalls"
  | "startDelivery"
  | "endPlanContinuation"
  | "fireTimer"
  | "settleUnconfirmedStart"
  | "providerResumed"
  | "modelForTurn"
  | "hasStartingDeliveries"
  | "stats";

/** `runtime:data.init`: the app's data folder (the database is `codebot.db` in it) and version. */
export interface DataInit {
  userData: string;
  appVersion: string;
}

export interface DataInitResult {
  enabled: boolean;
  path?: string | null;
  reason?: string;
}

/** `runtime:data.status`: reads answered by the database, passed to the app (area off), and failed (then the app
 * answered). */
export interface DataStatus {
  database: boolean;
  enabled: boolean;
  answered: number;
  passed: number;
  failed: number;
  lastError: string | null;
}

export class RustRuntime {
  readonly #rpc: RuntimeRpc;
  readonly #connectionListeners = new Set<(event: ConnectionEvent) => void>();
  readonly #hostScopes = new Map<string, HostScopeHandler>();
  readonly #turnsChanged = new Set<(payload: unknown) => void>();
  readonly #drainChanged = new Set<(payload: DrainChanged) => void>();
  #serving = 0;
  #planLimit: number | null = null;
  #dataInit: DataInit | null = null;
  /** `CODEBOT_RUST_RUNTIME` names `turns`: the Rust turn engine owns turns (AgentService builds `RustTurnRoute`). */
  readonly ownsTurns: boolean;
  readonly #parts: ReadonlySet<RuntimePart>;

  constructor(
    rpc: RuntimeRpc,
    events?: RuntimeEvents,
    options: { turns?: boolean; parts?: Iterable<RuntimePart> } = {},
  ) {
    this.#rpc = rpc;
    const parts = new Set<RuntimePart>(options.parts ?? []);
    if (options.turns === true) parts.add("turns");
    // The engines call back into the app (`runtime:host.call` events): without events no part can run.
    this.#parts = events === undefined ? new Set() : parts;
    this.ownsTurns = this.#parts.has("turns");
    events?.onEvent((event, payload) => {
      if (event === "runtime:host.call") void this.#serveHostCall(payload as HostCall);
      else if (event === "runtime:turns.changed") for (const listener of [...this.#turnsChanged]) listener(payload);
      else if (event === "runtime:drain.changed" && isDrainChanged(payload))
        for (const listener of [...this.#drainChanged]) listener(payload);
    });
  }

  /** A named part of `CODEBOT_RUST_RUNTIME` is on (and the sidecar can call back into the app). */
  uses(part: RuntimePart): boolean {
    return this.#parts.has(part);
  }

  /** Port calls of the engines that are being answered now. A caller that would wait for an engine skips the wait while
   * this is above zero (the engine that asked may hold the lock it needs). */
  get servingHostCalls(): number {
    return this.#serving;
  }

  async #serveHostCall(call: HostCall): Promise<void> {
    const handler = this.#hostScopes.get(call.scope);
    this.#serving += 1;
    let reply: Record<string, unknown>;
    try {
      if (!handler) throw new Error(`The app has no ports for scope ${call.scope}.`);
      const result = await handler(call);
      reply = { id: call.id, result: result === undefined ? null : result };
    } catch (error) {
      reply = { id: call.id, error: { message: error instanceof Error ? error.message : String(error) } };
    } finally {
      this.#serving -= 1;
    }
    await this.#rpc.request("runtime:host.reply", reply).catch(() => undefined);
  }

  /** Answer the port calls of one engine scope. Returns the function that stops answering. */
  serveHost(scope: string, handler: HostScopeHandler): () => void {
    this.#hostScopes.set(scope, handler);
    return () => {
      if (this.#hostScopes.get(scope) === handler) this.#hostScopes.delete(scope);
    };
  }

  /** Engine replies nobody asked for (see `TurnsChanged`): `{cause, reply}` or `{cause, error}`. Listeners run at once,
   * in the order of the sidecar's messages (before the port calls that follow the event). */
  onTurnsChanged(listener: (payload: TurnsChanged) => void): () => void {
    const wrapped = listener as (payload: unknown) => void;
    this.#turnsChanged.add(wrapped);
    return () => this.#turnsChanged.delete(wrapped);
  }

  /** A drain timer fired on the sidecar (see `DrainChanged`). Listeners run at once, in the order of the sidecar's
   * messages. */
  onDrainChanged(listener: (payload: DrainChanged) => void): () => void {
    this.#drainChanged.add(listener);
    return () => this.#drainChanged.delete(listener);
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
    if (this.#dataInit !== null) await this.data.init(this.#dataInit);
  }

  async #call<Result>(method: string, params: Record<string, unknown> = {}): Promise<Result> {
    return await this.#rpc.request<Result>(`runtime:${method}`, params);
  }

  /**
   * The Rust turn loop (`crates/runtime/src/host_ports/engines.rs`). Its ports are answered by the handler of scope
   * `turns` (`serveHost`). `ctx` names the engine request in the port calls it makes (the app keeps the sending client
   * under it).
   */
  readonly turns = {
    init: (options: {
      home: string;
      hasCheckFinish: boolean;
      hasStepDetail: boolean;
      nativePlan?: boolean;
      /** The abort poll of a waiting finish check (default 250 ms); 0 leaves the poll and the deadline to the app. */
      checkPollMs?: number;
      /** How long a finish check may take (default 30 s). */
      checkDeadlineMs?: number;
    }): Promise<EngineReply<null>> =>
      this.#call("turns.init", { ...options }),
    handleNotification: (input: {
      ctx: string;
      notification: { method: string; params: unknown };
      source: EngineSource;
      now: number;
    }): Promise<EngineReply<null>> => this.#call("turns.handleNotification", { ...input }),
    handleStreamingDelta: (input: {
      ctx: string;
      notification: { method: string; params: unknown };
      now: number;
    }): Promise<EngineReply<null>> => this.#call("turns.handleStreamingDelta", { ...input }),
    deliveriesStarting: (deliveryIds: readonly string[], pickedAt: number, providerStartMs: number | null) =>
      this.#call<EngineReply<null>>("turns.deliveriesStarting", { deliveryIds, pickedAt, providerStartMs }),
    takeTurnTiming: (turnId: string) => this.#call<EngineReply<TurnTimingView | null>>("turns.takeTurnTiming", { turnId }),
    startedTask: (turnId: string) => this.#call<EngineReply<null>>("turns.startedTask", { turnId }),
    trackItem: (itemId: string, turnId: string) => this.#call<EngineReply<null>>("turns.trackItem", { itemId, turnId }),
    forgetEnded: (turnId: string) => this.#call<EngineReply<null>>("turns.forgetEnded", { turnId }),
    markFailedTurn: (ctx: string, agentId: string, turnId: string) =>
      this.#call<EngineReply<null>>("turns.markFailedTurn", { ctx, agentId, turnId }),
    acknowledgeFailedTurn: (ctx: string, agentId: string, turnId: string) =>
      this.#call<EngineReply<null>>("turns.acknowledgeFailedTurn", { ctx, agentId, turnId }),
    interruptTurnsOf: (ctx: string, clientId: string, keepRecoverable: boolean, now: number) =>
      this.#call<EngineReply<null>>("turns.interruptTurnsOf", { ctx, clientId, keepRecoverable, now }),
    settleOrphanedTurn: (input: {
      ctx: string;
      agentId: string;
      threadId: string | null;
      turnId: string;
      terminal: "failed" | "interrupted";
      now: number;
    }) => this.#call<EngineReply<null>>("turns.settleOrphanedTurn", { ...input }),
    forgetAgent: (ctx: string, agentId: string) => this.#call<EngineReply<null>>("turns.forgetAgent", { ctx, agentId }),
    /** Forget a turn without completing it; `markEnded` for a settled turn, false for a hand-over to TypeScript. */
    dropTurn: (turnId: string, markEnded: boolean) =>
      this.#call<EngineReply<null>>("turns.dropTurn", { turnId, markEnded }),
    dispose: (ctx: string) => this.#call<EngineReply<null>>("turns.dispose", { ctx }),
    /** `requestNoUpdate` of the loop: `quiet`, `shown`, `unanswered` or null. */
    requestNoUpdate: (input: {
      ctx: string;
      agentId: string;
      threadId: string;
      turnId: string;
      channelRun: boolean;
      now: number;
    }) => this.#call<EngineReply<"quiet" | "shown" | "unanswered" | null>>("turns.requestNoUpdate", { ...input }),
    reportRoutineFailure: (input: { ctx: string; agentId: string; turnId: string; reason: string; channelRun: boolean }) =>
      this.#call<EngineReply<boolean>>("turns.reportRoutineFailure", { ...input }),
    keepChannelTurnAnswers: (turnId: string) =>
      this.#call<EngineReply<null>>("turns.keepChannelTurnAnswers", { turnId }),
    /** A finish check ended: its result, or null (it failed, gave nothing, or the app gave up on it). */
    finishCheckDone: (ctx: string, turnId: string, result: unknown, now: number) =>
      this.#call<EngineReply<{ pending: boolean }>>("turns.finishCheckDone", { ctx, turnId, result, now }),
    /** One abort poll of a waiting finish check (only when `init` had `checkPollMs: 0`). */
    pollFinishCheck: (ctx: string, turnId: string, now: number) =>
      this.#call<EngineReply<{ pending: boolean }>>("turns.pollFinishCheck", { ctx, turnId, now }),
    /** Fire a loop timer now (`{$timer: n}`); it does not fire again later. */
    fireTimer: (ctx: string, handle: unknown, now: number) =>
      this.#call<EngineReply<null>>("turns.fireTimer", { ctx, handle, now }),
    probe: () => this.#call<EngineReply<null>>("turns.probe"),
    stats: () =>
      this.#call<
        EngineReply<{
          requests: number;
          hostCalls: number;
          failed: number;
          handedOver: Record<string, number>;
          started: boolean;
          timers: number;
          checks: number;
          checksStarted: number;
          checksSkipped: number;
        }>
      >("turns.stats"),
  };

  /** Boot recovery (`crates/runtime/src/boot_recovery.rs`); ports in scope `boot`. */
  readonly boot = {
    call: <Result = unknown>(
      method:
        | "setProviderName"
        | "setProjectWorkspace"
        | "recoverPersistedTurns"
        | "orphanDeliveriesOf"
        | "orphanDeliveriesOfAgent"
        | "hasOrphanedOwnChatDelivery"
        | "reconcileUnresolvedDeliveries",
      params: Record<string, unknown>,
    ): Promise<EngineReply<Result>> => this.#call(`boot.${method}`, params),
  };

  /** Thread rotation and handoff (`crates/runtime/src/thread_lifecycle.rs`); ports in scope `threads`. */
  readonly threads = {
    call: <Result = unknown>(
      method:
        | "consumePendingHandoff"
        | "setPendingHandoff"
        | "deletePendingHandoff"
        | "rotatesSession"
        | "retireProviderSession"
        | "rotateProviderSession"
        | "dropRefusedProviderSession"
        | "buildProviderHandoff",
      params: Record<string, unknown>,
    ): Promise<EngineReply<Result>> => this.#call(`threads.${method}`, params),
  };

  /**
   * The data ports of the engines (part `data`, `crates/runtime/src/host_ports/data.rs`): reads of the conversation,
   * session and usage tables run on the sidecar's own app database instead of coming back to the app as port calls.
   * `init` opens the database in the app's data folder; a table whose `CODEBOT_RUST_DB_<AREA>` switch is off stays on the
   * app's ports. Writes always stay on the app's ports.
   */
  readonly data = {
    init: (input: DataInit): Promise<DataInitResult> => {
      this.#dataInit = input;
      return this.#call("data.init", { ...input });
    },
    status: (): Promise<DataStatus> => this.#call("data.status"),
  };

  /** Drain holds, scheduling and delivery starts (`crates/runtime/src/drain_scheduler.rs`); ports in scope `drain`. Its
   * timers run on the sidecar and report with `onDrainChanged`. */
  readonly drain = {
    call: <Result = unknown>(method: DrainMethod, params: Record<string, unknown>): Promise<EngineReply<Result>> =>
      this.#call(`drain.${method}`, params),
  };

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

  /**
   * `displayMessageReferences` and `chatTagReferences` (packages/contracts, crates/runtime/src/display_references.rs):
   * the text of a chat message as the model sees it, with the tags and attachment references expanded. The service
   * redacts secrets. `tags` is `{ tabs, threads }` from the app (what the TS gets as `TagReferenceSource`).
   */
  readonly displayReferences = {
    displayMessageReferences: (input: {
      text: string;
      attachments?: readonly { id: string; name: string }[];
      agentNames?: Readonly<Record<string, string>>;
      fileHeadings?: boolean;
      tags?: { tabs?: readonly unknown[]; threads?: readonly unknown[] } | null;
      home?: string;
      windows?: boolean;
    }): Promise<string> => this.#call("displayReferences.displayMessageReferences", { ...input }),
    chatTagReferences: <R = unknown>(text: string): Promise<R[]> =>
      this.#call("displayReferences.chatTagReferences", { text }),
  };

  /**
   * The question, approval and takeover texts and results of agent/prompts.ts, plan-approval.ts and the runtime
   * snapshot compaction (crates/runtime/src/attention_prompts.rs). Every method is a pure function of its params:
   * the shapes are the TypeScript ones (see the replay test tests/attention_prompts.rs for what each takes).
   */
  readonly attention = {
    call: <R = unknown>(method: AttentionMethod, params: Record<string, unknown> = {}): Promise<R> =>
      this.#call(`attention.${method}`, params),
    planApprovalQuestion: <R = unknown>(planText: unknown): Promise<R> =>
      this.#call("attention.planApprovalQuestion", { planText }),
    commandText: (params: unknown): Promise<string | null> => this.#call("attention.commandText", { params }),
    compactRuntimeApproval: <R = unknown>(approval: unknown): Promise<R> =>
      this.#call("attention.compactRuntimeApproval", { approval }),
    compactRuntimeQuestion: <R = unknown>(question: unknown): Promise<R> =>
      this.#call("attention.compactRuntimeQuestion", { question }),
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
    | (RuntimeRpc & {
        readonly status: string;
        onStatus?: (listener: (status: string) => void) => unknown;
        onEvent?: RuntimeEvents["onEvent"];
      })
    | null
    | undefined,
  env: Readonly<Record<string, string | undefined>> = process.env,
  app?: DataInit & { logger?: { info(message: string): void; warn(message: string): void } },
): RustRuntime | null {
  if (!rustRuntimeEnabled(env) || !client || client.status !== "ready") return null;
  const events = client.onEvent ? { onEvent: client.onEvent.bind(client) } : undefined;
  const runtime = new RustRuntime(client, events, { parts: rustRuntimeParts(env) });
  // Part `data`: the engines read their data from the sidecar's app database. Until the answer arrives (or when it
  // fails) the reads stay port calls, which give the same answers.
  if (runtime.uses("data") && app) {
    const { logger, userData, appVersion } = app;
    void runtime.data.init({ userData, appVersion }).then(
      (result) =>
        result.enabled
          ? logger?.info(`The Rust runtime reads its data from ${result.path ?? "the app database"}.`)
          : logger?.warn(
              `The Rust runtime keeps its data reads on the app. ${result.reason ?? "The sidecar did not open the app database."}`,
            ),
      (error: unknown) =>
        logger?.warn(
          `The Rust runtime keeps its data reads on the app. ${error instanceof Error ? error.message : String(error)}`,
        ),
    );
  }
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
