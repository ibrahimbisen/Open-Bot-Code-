// The turn loop with the Rust turn engine as owner of turns (CODEBOT_RUST_RUNTIME names `turns`, off by default).
//
// `RustTurnRoute` has the shape of the TypeScript `TurnLifecycle` that AgentService uses (`TurnLoop`). It sends provider
// events to the Rust engine (`runtime:turns.*`, crates/runtime/src/host_ports/engines.rs), whose ported loop calls the
// same dependency objects the TypeScript loop would (answered by `HostPortServer`, scope `turns`). The TypeScript
// `TurnLifecycle` stays inside as the fallback:
//
// - Ownership is per turn. A turn whose `turn/started` reaches the engine is owned by Rust. Channel and messaging-lane
//   turns are Rust's only when `CODEBOT_RUST_RUNTIME` also names `channels`; otherwise they stay TypeScript. Turns that
//   started before (or without) a `turn/started` here stay TypeScript. Events of a Codex child thread go to the loop
//   that saw the parent turn start the child.
// - Hand-over: an event the Rust loop could not run comes back `unsupported`. The engine sent nothing that only
//   announces (deferred effects), so the TypeScript loop takes the turn over with the engine's state of it from before
//   the event (`TurnLifecycle.adoptTurn`), runs the event and the rest of the turn; Rust forgets it.
// - Events run one at a time, in arrival order, through one queue, whichever loop runs them. The operations that tool
//   calls make on a turn (`requestNoUpdate`, `reportRoutineFailure`) go through the same queue and are Effects.
// - Reads that TypeScript code makes synchronously (`turnStartedAt`, `hasEnded`, `failedTurns`, `quietChannelTurn`,
//   `channelNote`, ...) are answered from the probe the engine sends with every reply, merged with the TypeScript loop's
//   own answer. The engine sends the probe of an operation before the effects that announce it (UI events, drain
//   scheduling, channel mirroring), so app code that those effects run reads the state after the operation. Reads made
//   while an operation is still running see the state from before it.
// - Finish checks: the engine does not call `hooks.checkFinish` itself. A reply names the checks it started; the route
//   runs each one and reports its end (`turns.finishCheckDone`). The engine runs the 250 ms abort poll and the 30 s
//   deadline; a check that the turn no longer waits for (not in the probe any more) is interrupted.
// - If the sidecar connection is lost, the route stops using Rust for the rest of the session (its turn state is gone).
import type { AgentSummary } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Cause, Effect, Exit } from "effect";
import type { EngineReply, EngineSource, RustRuntime, StartedCheck, TurnProbe } from "../../main/rust-bridge/runtime";
import type { AgentClient } from "../agent-client";
import { readCapturedSteps } from "./handoff-tool-steps";
import { ClientIds, HostPortServer, isSnapshotJson, replaceInPlace } from "./rust-host-ports";
import { type SkillLoad, skillLoadTokens } from "./skill-loads";
import type { DeliveryStart, HandedOverTurn, TurnLifecycle, TurnLifecycleOptions, TurnTiming } from "./turn-lifecycle";
import { collectProviderUsage } from "./usage-collection";
import { codexSandboxMode } from "./workspace-sandbox";

const logger = createCodeBotLogger("rust-turn-route");

/** What AgentService and its helpers use of the turn loop. */
export type TurnLoop = Pick<
  TurnLifecycle,
  | "fileHistory"
  | "failedTurns"
  | "subagentTurns"
  | "backgroundProcesses"
  | "backgroundWork"
  | "forgetAgent"
  | "deliveriesStarting"
  | "takeTurnTiming"
  | "turnStartedAt"
  | "startedTask"
  | "earliestRunningTurnStartedAt"
  | "lastEventAt"
  | "trackItem"
  | "continuesAfterProviderExit"
  | "markFailedTurn"
  | "acknowledgeFailedTurn"
  | "dispose"
  | "interruptTurnsOf"
  | "hasEnded"
  | "forgetEnded"
  | "isCompleting"
  | "handleNotification"
  | "handleStreamingDelta"
  | "quietChannelTurn"
  | "channelNote"
  | "keepChannelTurnAnswers"
  | "workingCodexChildren"
  | "codexSubagentParent"
> & {
  // `Effect.fn` with a `this` parameter: the plain function type, so the route can implement it.
  settleOrphanedTurn(
    agentId: string,
    threadId: string | null,
    turnId: string,
    terminal: "failed" | "interrupted",
  ): Effect.Effect<void>;
  /** `TurnLifecycle.requestNoUpdate`, as an Effect: the Rust engine answers it asynchronously. */
  requestNoUpdate(
    agentId: string,
    threadId: string,
    turnId: string,
    channelRun?: boolean,
  ): Effect.Effect<ReturnType<TurnLifecycle["requestNoUpdate"]>>;
  /** `TurnLifecycle.reportRoutineFailure`, as an Effect (see `requestNoUpdate`). */
  reportRoutineFailure(agentId: string, turnId: string, reason: string, channelRun?: boolean): Effect.Effect<boolean>;
};

/**
 * The TypeScript loop as a `TurnLoop` (CODEBOT_RUST_RUNTIME off): every member is the loop's own, bound to it; the two
 * operations that are Effects in `TurnLoop` run the synchronous ones.
 */
export function typeScriptTurnLoop(ts: TurnLifecycle): TurnLoop {
  const own = {
    requestNoUpdate: ((agentId, threadId, turnId, channelRun) =>
      Effect.sync(() => ts.requestNoUpdate(agentId, threadId, turnId, channelRun))) satisfies TurnLoop["requestNoUpdate"],
    reportRoutineFailure: ((agentId, turnId, reason, channelRun) =>
      Effect.sync(() => ts.reportRoutineFailure(agentId, turnId, reason, channelRun))) satisfies TurnLoop["reportRoutineFailure"],
  };
  return new Proxy(ts, {
    get(target, key) {
      if (key === "requestNoUpdate") return own.requestNoUpdate;
      if (key === "reportRoutineFailure") return own.reportRoutineFailure;
      const value: unknown = Reflect.get(target, key, target);
      return typeof value === "function" ? (value as (...args: unknown[]) => unknown).bind(target) : value;
    },
  }) as unknown as TurnLoop;
}

type CheckFinish = NonNullable<TurnLifecycleOptions["hooks"]["checkFinish"]>;

type Notification = Parameters<TurnLifecycle["handleNotification"]>[0];

const OWNER_LIMIT = 2048;

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

/** The turn id of a provider event: `params.turnId` or `params.turn.id`. */
export function turnIdOf(params: unknown): string | null {
  const p = record(params);
  return text(p?.turnId) ?? text(record(p?.turn)?.id);
}

function bounded(set: Set<string>, value: string): void {
  set.delete(value);
  set.add(value);
  for (const oldest of set) {
    if (set.size <= OWNER_LIMIT) break;
    set.delete(oldest);
  }
}

export interface RustTurnRouteOptions {
  rust: RustRuntime;
  /** The TypeScript loop: the fallback and the owner of everything the Rust loop does not hold. */
  ts: TurnLifecycle;
  /** The same dependencies the TypeScript loop got. */
  deps: TurnLifecycleOptions;
  home: string;
}

export class RustTurnRoute implements TurnLoop {
  readonly #rust: RustRuntime;
  readonly #ts: TurnLifecycle;
  readonly #deps: TurnLifecycleOptions;
  readonly #clients = new ClientIds();
  readonly #ports: HostPortServer;
  readonly #rustTurns = new Set<string>();
  readonly #tsTurns = new Set<string>();
  #queue: Promise<void> = Promise.resolve();
  #disabled = false;
  #seq = 0;
  // The probe cache (see the header).
  #running: NonNullable<TurnProbe["running"]> = {};
  #completing = new Set<string>();
  #ended = new Set<string>();
  #failed = new Map<string, string>();
  #lastEventAt = new Map<string, number>();
  #waiting: NonNullable<TurnProbe["waiting"]> = {};
  #timings = new Map<string, TurnTiming>();
  #states: NonNullable<TurnProbe["states"]> = {};
  #subagents: NonNullable<TurnProbe["subagents"]> = [];
  #processes: NonNullable<TurnProbe["processes"]> = [];
  #codexChildren: NonNullable<TurnProbe["codexChildren"]> = {};
  #codexChildTurns: NonNullable<TurnProbe["codexChildTurns"]> = {};
  #checks = new Set<string>();
  #quietChannel = new Set<string>();
  #channelNotes: NonNullable<TurnProbe["channelNotes"]> = {};
  /** The probe number each section was taken from (an older section is out of date). */
  readonly #sectionSeq = new Map<string, number>();
  /** Turns whose channel answers stay shown (`keepChannelTurnAnswers`), until the engine has it too. */
  readonly #keptAnswers = new Set<string>();
  /** The finish checks the route runs, by turn. */
  readonly #runningChecks = new Map<string, AbortController>();
  readonly #channelTurns: boolean;
  readonly #handedOver = new Map<string, number>();
  readonly #stopServing: () => void;
  readonly #stopChanged: () => void;
  readonly #stopConnection: () => void;
  readonly ready: Promise<boolean>;

  constructor(options: RustTurnRouteOptions) {
    this.#rust = options.rust;
    this.#ts = options.ts;
    this.#deps = options.deps;
    this.#channelTurns = options.rust.uses("channels");
    const { conversation, store, hooks } = options.deps;
    this.#ports = new HostPortServer({
      deps: { ...options.deps, fileHistory: options.ts.fileHistory } as unknown as Record<string, unknown>,
      clients: this.#clients,
      liveSnapshot: (snapshot) =>
        conversation.ensureSnapshot(snapshot.agentId, snapshot.threadId) as unknown as Record<string, unknown>,
      special: {
        "conversation.$putSnapshot": ([agentId, threadId, snapshot]) => {
          const live = conversation.ensureSnapshot(agentId as string, threadId as string);
          // The argument was already written into the live object while decoding; a plain copy is written here.
          if (snapshot !== live && isSnapshotJson(snapshot))
            replaceInPlace(live as unknown as Record<string, unknown>, snapshot as unknown as Record<string, unknown>);
          return null;
        },
        "conversation.$currentSnapshot": ([agentId, threadId]) =>
          conversation.ensureSnapshot(agentId as string, threadId as string),
        // Module functions of the TS loop (not dependencies), with the limits the loop puts on them.
        "handoffToolSteps.readCapturedSteps": ([source, threadId, turnId]) =>
          readCapturedSteps(source as AgentClient, threadId as string, (turnId as string | null) ?? undefined).pipe(
            Effect.timeout("2 seconds"),
          ),
        "skillLoads.skillLoadTokens": ([load, place]) =>
          skillLoadTokens(load as SkillLoad, place as Parameters<typeof skillLoadTokens>[1]),
        "workspaceSandbox.codexSandboxMode": ([agent]) => codexSandboxMode(agent as Parameters<typeof codexSandboxMode>[0]),
        // `collectProviderUsage` is a function call in the TS loop, not a dependency; its failure is reported here
        // because the engine sends usage as a deferred effect and does not wait for the answer.
        "usage.collect": ([agent, session, method, params]) => {
          try {
            collectProviderUsage(
              store.database.usage,
              agent as Pick<AgentSummary, "id" | "model">,
              session as never,
              method as string,
              params,
            );
          } catch {
            hooks.emitError(
              "usage_collection_failed",
              new Error("Usage data could not be saved."),
              (agent as { id?: string }).id,
            );
          }
          return null;
        },
      },
    });
    this.#stopServing = this.#rust.serveHost("turns", (call) => this.#ports.handle(call));
    this.#stopChanged = this.#rust.onTurnsChanged((payload) => {
      if (payload.reply) this.#take(payload.reply, payload.cause);
      if (payload.error) logger.warn("A Rust turn timer or finish check failed.", { cause: payload.cause, error: payload.error });
    });
    this.#stopConnection = this.#rust.onConnection((event) => {
      if (event === "lost" && !this.#disabled) {
        logger.warn("The Rust runtime is gone; turns run on the TypeScript loop for the rest of the session.");
        this.#disabled = true;
      }
    });
    const init = this.#rust.turns
      .init({
        home: options.home,
        hasCheckFinish: typeof hooks.checkFinish === "function",
        hasStepDetail: typeof hooks.recordStepDetail === "function",
      })
      .then((reply) => {
        if (reply.status !== "ok") throw new Error(reply.status === "failed" ? reply.message : reply.reason);
        logger.info("The Rust turn engine runs new turns.", { channelTurns: this.#channelTurns });
        return true;
      })
      .catch((error: unknown) => {
        logger.warn("The Rust turn engine did not start; turns run on the TypeScript loop.", { error });
        this.#disabled = true;
        return false;
      });
    this.ready = init;
    this.#queue = init.then(() => undefined);
  }

  /** How often turns went back to the TypeScript loop, by reason (for diagnostics and tests). */
  handedOver(): ReadonlyMap<string, number> {
    return this.#handedOver;
  }

  get fileHistory(): TurnLifecycle["fileHistory"] {
    return this.#ts.fileHistory;
  }

  // ------------------------------------------------------------------ queue and ownership

  #enqueue(work: () => Promise<void>): Promise<void> {
    const next = this.#queue.then(work).catch((error: unknown) => {
      logger.error("A turn event failed.", { error });
    });
    this.#queue = next;
    return next;
  }

  /** `#enqueue` for work with an answer; a failure goes to the caller (the queue goes on). */
  #enqueueResult<T>(work: () => Promise<T>): Promise<T> {
    const result = this.#queue.then(work);
    this.#queue = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  /** Requests that need no answer: sent at once (they wait for the engine lock, not for this queue). */
  #tell(work: () => Promise<EngineReply>): void {
    if (this.#disabled) return;
    void work().then(
      (reply) => this.#take(reply, "call"),
      (error: unknown) => logger.warn("A Rust turn call failed.", { error }),
    );
  }

  #isRust(turnId: string): boolean {
    return !this.#tsTurns.has(turnId) && (this.#rustTurns.has(turnId) || turnId in this.#running);
  }

  #owner(method: string, params: unknown): "rust" | "ts" {
    if (this.#disabled) return "ts";
    const p = record(params);
    const threadId = text(p?.threadId);
    const { conversation, hooks } = this.#deps;
    const agentId = threadId ? conversation.agentForThread(threadId) : undefined;
    // A Codex child thread belongs to the loop that saw its parent start it.
    if (threadId && !agentId) return threadId in this.#codexChildren ? "rust" : "ts";
    const turnId = turnIdOf(params);
    if (turnId) {
      if (this.#tsTurns.has(turnId)) return "ts";
      if (this.#isRust(turnId)) return "rust";
      if (method !== "turn/started" || !threadId || !agentId) return "ts";
      const publicThreadId = conversation.publicThreadId(agentId, threadId);
      if (
        !this.#channelTurns &&
        (conversation.channelForThread(publicThreadId) || hooks.inMessagingLane(agentId, publicThreadId))
      ) {
        bounded(this.#tsTurns, turnId);
        return "ts";
      }
      return "rust";
    }
    return threadId && Object.values(this.#running).some((turn) => turn.threadId === threadId) ? "rust" : "ts";
  }

  /**
   * The TypeScript loop takes the turn over, with the state the engine sent with its last reply (before the event that
   * it could not handle: events run one at a time). The engine forgets the turn.
   */
  #handOver(turnId: string, reason: string): void {
    this.#rustTurns.delete(turnId);
    bounded(this.#tsTurns, turnId);
    this.#handedOver.set(reason, (this.#handedOver.get(reason) ?? 0) + 1);
    const state = this.#states[turnId];
    if (state) {
      const client = this.#clients.get(state.running.client.$client);
      if (client) this.#ts.adoptTurn(state as unknown as HandedOverTurn, client);
      else logger.warn("A turn could not be handed over: its provider client is gone.", { turnId });
      delete this.#states[turnId];
    }
    if (turnId in this.#running || state) {
      delete this.#running[turnId];
      this.#tell(() => this.#rust.turns.dropTurn(turnId, false));
    }
  }

  #take(reply: EngineReply, what: string): EngineReply {
    const probe = reply.probe;
    if (probe) {
      // A section older than the one already taken is out of date (a reply can arrive after a newer event).
      const seq = reply.probeSeq;
      const fresh = (section: keyof TurnProbe) => {
        if (probe[section] === undefined) return false;
        if (seq === undefined) return true;
        if ((this.#sectionSeq.get(section) ?? 0) > seq) return false;
        this.#sectionSeq.set(section, seq);
        return true;
      };
      if (fresh("running") && probe.running) this.#running = probe.running;
      if (fresh("completing") && probe.completing) this.#completing = new Set(probe.completing);
      if (fresh("ended") && probe.ended) this.#ended = new Set(probe.ended);
      if (fresh("failed") && probe.failed) this.#failed = new Map(probe.failed);
      if (fresh("lastEventAt") && probe.lastEventAt) this.#lastEventAt = new Map(Object.entries(probe.lastEventAt));
      if (fresh("waiting") && probe.waiting) this.#waiting = probe.waiting;
      if (fresh("timings") && probe.timings) this.#timings = new Map(Object.entries(probe.timings));
      if (fresh("states") && probe.states) this.#states = probe.states;
      if (fresh("subagents") && probe.subagents) this.#subagents = probe.subagents;
      if (fresh("processes") && probe.processes) this.#processes = probe.processes;
      if (fresh("codexChildren") && probe.codexChildren) this.#codexChildren = probe.codexChildren;
      if (fresh("codexChildTurns") && probe.codexChildTurns) this.#codexChildTurns = probe.codexChildTurns;
      if (fresh("quietChannel") && probe.quietChannel) this.#quietChannel = new Set(probe.quietChannel);
      if (fresh("channelNotes") && probe.channelNotes) this.#channelNotes = probe.channelNotes;
      if (fresh("checks") && probe.checks) {
        this.#checks = new Set(probe.checks);
        // A check the turn no longer waits for (the abort poll or the deadline ended it, or the turn was dropped).
        for (const [turnId, running] of this.#runningChecks)
          if (!this.#checks.has(turnId)) {
            this.#runningChecks.delete(turnId);
            running.abort();
          }
      }
    }
    for (const check of reply.checks ?? []) this.#startCheck(check);
    for (const failure of reply.quietFailures ?? []) logger.warn("A port call of the Rust turn loop failed.", { what, failure });
    if (reply.status === "failed") logger.warn("The Rust turn loop failed an operation.", { what, message: reply.message });
    return reply;
  }

  /** Run a finish check the engine started, and report its end (the result, or null when it failed). */
  #startCheck(check: StartedCheck): void {
    const { turnId } = check;
    this.#runningChecks.get(turnId)?.abort();
    const run: CheckFinish | undefined = this.#deps.hooks.checkFinish;
    if (!run) {
      this.#finishCheck(turnId, null);
      return;
    }
    const running = new AbortController();
    this.#runningChecks.set(turnId, running);
    const effect = Effect.suspend(() => run(check.agentId, check.input as Parameters<CheckFinish>[1])).pipe(
      Effect.catchCause((cause) =>
        Effect.sync(() => {
          logger.warn("The finish check of a turn failed.", { error: Cause.squash(cause) });
          return null;
        }),
      ),
    );
    void Effect.runPromiseExit(effect, { signal: running.signal }).then((exit) => {
      if (this.#runningChecks.get(turnId) !== running) return;
      this.#runningChecks.delete(turnId);
      if (Exit.isSuccess(exit)) this.#finishCheck(turnId, exit.value);
    });
  }

  #finishCheck(turnId: string, result: unknown): void {
    void this.#enqueue(async () => {
      if (this.#disabled || !this.#checks.has(turnId)) return;
      await this.#engineOperation("finishCheckDone", null, (ctx) =>
        this.#rust.turns.finishCheckDone(ctx, turnId, result ?? null, Date.now()),
      );
    });
  }

  #source(client: AgentClient): EngineSource {
    return {
      id: this.#clients.idOf(client),
      provider: client.provider,
      contextCompaction: client.contextCompaction ?? null,
      compactsOnDemand: client.compactsOnDemand === true,
      compactsItself: client.compactsItself === true,
      modelAddressVariable: client.modelAddressVariable ?? null,
      hasContextWindow: typeof client.contextWindow === "function",
      wakesAfterBackgroundWork: typeof client.wakesAfterBackgroundWork === "function",
      wakesAfterLostWork: typeof client.wakeAfterLostWork === "function",
    };
  }

  async #runTs(effect: Effect.Effect<unknown, unknown>): Promise<void> {
    const exit = await Effect.runPromiseExit(effect);
    if (Exit.isFailure(exit)) logger.error("The TypeScript turn loop failed an event.", { cause: exit.cause });
  }

  async #route(notification: Notification, client: AgentClient | null): Promise<void> {
    const runTs = () =>
      client
        ? this.#runTs(this.#ts.handleNotification(notification, client))
        : Promise.resolve(this.#ts.handleStreamingDelta(notification));
    if (this.#owner(notification.method, notification.params) === "ts") return runTs();
    const ctx = `n${++this.#seq}`;
    const close = this.#ports.open(ctx, client);
    let reply: EngineReply;
    try {
      const body = { method: notification.method, params: notification.params };
      reply = client
        ? await this.#rust.turns.handleNotification({ ctx, notification: body, source: this.#source(client), now: Date.now() })
        : await this.#rust.turns.handleStreamingDelta({ ctx, notification: body, now: Date.now() });
    } catch (error) {
      // The sidecar did not answer: its state cannot be trusted any more.
      logger.warn("The Rust turn engine failed; turns run on the TypeScript loop from now on.", { error });
      this.#disabled = true;
      return runTs();
    } finally {
      close();
    }
    const turnId = turnIdOf(notification.params);
    if (reply.status === "unsupported") {
      // The state from before this event goes to the TypeScript loop, which runs the event again (the engine held
      // back what it would only have announced).
      if (turnId) this.#handOver(turnId, reply.reason);
      else this.#handedOver.set(reply.reason, (this.#handedOver.get(reply.reason) ?? 0) + 1);
      this.#take({ ...reply, probe: reply.probe ? { ...reply.probe, states: undefined } : reply.probe }, notification.method);
      if (turnId) {
        delete this.#running[turnId];
        delete this.#states[turnId];
      }
      return runTs();
    }
    this.#take(reply, notification.method);
    if (turnId && notification.method === "turn/started" && turnId in this.#running && !this.#rustTurns.has(turnId)) {
      bounded(this.#rustTurns, turnId);
      logger.info("A turn runs on the Rust turn engine.", { turnId });
    }
  }

  // ------------------------------------------------------------------ events

  readonly handleNotification: TurnLoop["handleNotification"] = (notification, source) =>
    Effect.promise(() => this.#enqueue(() => this.#route(notification, source)));

  readonly handleStreamingDelta: TurnLoop["handleStreamingDelta"] = (notification) => {
    void this.#enqueue(() => this.#route(notification, null));
  };

  // ------------------------------------------------------------------ reads (probe cache merged with the TS loop)

  readonly failedTurns: TurnLoop["failedTurns"] = () => {
    const merged = new Map(this.#ts.failedTurns());
    for (const [agentId, turnId] of this.#failed) merged.set(agentId, turnId);
    return merged;
  };

  readonly turnStartedAt: TurnLoop["turnStartedAt"] = (turnId) =>
    this.#running[turnId]?.startedAt ?? this.#ts.turnStartedAt(turnId);

  readonly earliestRunningTurnStartedAt: TurnLoop["earliestRunningTurnStartedAt"] = () => {
    const starts = Object.values(this.#running).map((turn) => turn.startedAt);
    const ts = this.#ts.earliestRunningTurnStartedAt();
    if (ts !== null) starts.push(ts);
    return starts.length === 0 ? null : Math.min(...starts);
  };

  readonly lastEventAt: TurnLoop["lastEventAt"] = (agentId) => {
    const rust = this.#lastEventAt.get(agentId) ?? null;
    const ts = this.#ts.lastEventAt(agentId);
    return rust === null ? ts : ts === null ? rust : Math.max(rust, ts);
  };

  readonly hasEnded: TurnLoop["hasEnded"] = (turnId) => this.#ended.has(turnId) || this.#ts.hasEnded(turnId);

  readonly isCompleting: TurnLoop["isCompleting"] = (turnId) =>
    this.#completing.has(turnId) || this.#ts.isCompleting(turnId);

  readonly takeTurnTiming: TurnLoop["takeTurnTiming"] = (turnId) => {
    const timing = this.#timings.get(turnId);
    if (timing) {
      this.#timings.delete(turnId);
      this.#tell(() => this.#rust.turns.takeTurnTiming(turnId));
      this.#ts.takeTurnTiming(turnId);
      return timing;
    }
    return this.#ts.takeTurnTiming(turnId);
  };

  readonly subagentTurns: TurnLoop["subagentTurns"] = (agentIds) => {
    const rust = this.#subagents.filter((turn) => agentIds.has(turn.agentId));
    const agents = new Set(rust.map((turn) => turn.agentId));
    return [...this.#ts.subagentTurns(agentIds).filter((turn) => !agents.has(turn.agentId)), ...rust];
  };

  readonly backgroundProcesses: TurnLoop["backgroundProcesses"] = (agentIds) => {
    const rust = (this.#processes as ReturnType<TurnLifecycle["backgroundProcesses"]>).filter((process) =>
      agentIds.has(process.agentId),
    );
    const ids = new Set(rust.map((process) => `${process.agentId}\u0000${process.id}`));
    return [
      ...this.#ts.backgroundProcesses(agentIds).filter((process) => !ids.has(`${process.agentId}\u0000${process.id}`)),
      ...rust,
    ];
  };

  readonly backgroundWork: TurnLoop["backgroundWork"] = (agentIds) => {
    const work = this.#ts.backgroundWork(agentIds);
    const { conversation, store, hooks } = this.#deps;
    for (const [threadId, { agentId, since }] of Object.entries(this.#waiting)) {
      if (!agentIds.has(agentId)) continue;
      const publicThreadId = conversation.publicThreadId(agentId, threadId);
      const taskId = conversation.isTaskThread(publicThreadId) ? hooks.taskForThread(publicThreadId) : null;
      const ownChat = !conversation.isRoutineSession(threadId) && publicThreadId === store.get(agentId)?.threadId;
      if (taskId !== null || ownChat) work.push({ agentId, taskId, since });
    }
    return work;
  };

  // ------------------------------------------------------------------ writes that both loops keep

  readonly deliveriesStarting: TurnLoop["deliveriesStarting"] = (deliveryIds, start: DeliveryStart) => {
    this.#ts.deliveriesStarting(deliveryIds, start);
    this.#tell(() => this.#rust.turns.deliveriesStarting(deliveryIds, start.pickedAt, start.providerStartMs));
  };

  readonly startedTask: TurnLoop["startedTask"] = (turnId) => {
    this.#ts.startedTask(turnId);
    this.#tell(() => this.#rust.turns.startedTask(turnId));
  };

  readonly trackItem: TurnLoop["trackItem"] = (itemId, turnId) => {
    this.#ts.trackItem(itemId, turnId);
    this.#tell(() => this.#rust.turns.trackItem(itemId, turnId));
  };

  readonly forgetEnded: TurnLoop["forgetEnded"] = (turnId) => {
    this.#ts.forgetEnded(turnId);
    this.#ended.delete(turnId);
    this.#tell(() => this.#rust.turns.forgetEnded(turnId));
  };

  readonly markFailedTurn: TurnLoop["markFailedTurn"] = (agentId, turnId) => {
    if (this.#isRust(turnId)) {
      this.#failed.set(agentId, turnId);
      this.#tell(() => this.#rust.turns.markFailedTurn("", agentId, turnId));
    } else this.#ts.markFailedTurn(agentId, turnId);
  };

  readonly acknowledgeFailedTurn: TurnLoop["acknowledgeFailedTurn"] = (agentId, turnId) => {
    if (this.#failed.get(agentId) === turnId) {
      this.#failed.delete(agentId);
      this.#tell(() => this.#rust.turns.acknowledgeFailedTurn("", agentId, turnId));
    }
    this.#ts.acknowledgeFailedTurn(agentId, turnId);
  };

  readonly forgetAgent: TurnLoop["forgetAgent"] = (agentId) => {
    this.#ts.forgetAgent(agentId);
    this.#failed.delete(agentId);
    this.#lastEventAt.delete(agentId);
    this.#tell(() => this.#rust.turns.forgetAgent("", agentId));
  };

  // ------------------------------------------------------------------ operations of the TS loop only

  readonly continuesAfterProviderExit: TurnLoop["continuesAfterProviderExit"] = (agentId, turnId, deliveryIds) =>
    this.#ts.continuesAfterProviderExit(agentId, turnId, deliveryIds);

  /**
   * An operation of a tool call on a turn: the engine runs it when it owns the turn (in the queue, after the events
   * before it), else the TypeScript loop. When the engine cannot run it, the turn is handed over first; when the engine
   * fails it, the Effect dies, as the TypeScript loop's operation would throw.
   */
  #turnOperation<A>(
    turnId: string,
    what: string,
    ts: () => A,
    send: (ctx: string) => Promise<EngineReply<A>>,
  ): Effect.Effect<A> {
    return Effect.promise(async () => {
      if (this.#disabled || !this.#isRust(turnId)) return ts();
      // Called from inside a port answer, waiting for the queue could hold the engine that waits for that answer.
      if (this.#rust.servingHostCalls > 0) {
        this.#handOver(turnId, what);
        return ts();
      }
      const outcome = await this.#enqueueResult(async (): Promise<{ value: A } | { failed: string } | null> => {
        if (this.#disabled || !this.#isRust(turnId)) return null;
        const replies: EngineReply<A>[] = [];
        const client = this.#clients.get(this.#running[turnId]?.clientId ?? "") ?? null;
        const done = await this.#engineOperation(what, client, async (ctx) => {
          const reply = await send(ctx);
          replies.push(reply);
          return reply;
        });
        const reply = replies[0];
        if (!done || reply === undefined) {
          if (this.#isRust(turnId)) this.#handOver(turnId, what);
          return null;
        }
        if (reply.status === "ok") return { value: reply.result };
        if (reply.status === "failed") return { failed: reply.message };
        return null;
      });
      if (outcome === null) return ts();
      if ("failed" in outcome) throw new Error(outcome.failed);
      return outcome.value;
    });
  }

  readonly requestNoUpdate: TurnLoop["requestNoUpdate"] = (agentId, threadId, turnId, channelRun = false) =>
    this.#turnOperation(
      turnId,
      "no-update request",
      () => this.#ts.requestNoUpdate(agentId, threadId, turnId, channelRun),
      (ctx) => this.#rust.turns.requestNoUpdate({ ctx, agentId, threadId, turnId, channelRun, now: Date.now() }),
    );

  readonly reportRoutineFailure: TurnLoop["reportRoutineFailure"] = (agentId, turnId, reason, channelRun = false) =>
    this.#turnOperation(
      turnId,
      "routine failure report",
      () => this.#ts.reportRoutineFailure(agentId, turnId, reason, channelRun),
      (ctx) => this.#rust.turns.reportRoutineFailure({ ctx, agentId, turnId, reason, channelRun }),
    );

  readonly quietChannelTurn: TurnLoop["quietChannelTurn"] = (turnId) =>
    (this.#quietChannel.has(turnId) && !this.#keptAnswers.has(turnId)) || this.#ts.quietChannelTurn(turnId);

  readonly channelNote: TurnLoop["channelNote"] = (turnId, messageId) => {
    if (this.#channelNotes[turnId]?.includes(messageId)) return "result";
    const state = this.#states[turnId];
    if (!state || !this.#isRust(turnId)) return this.#ts.channelNote(turnId, messageId);
    const running = state.running as { narration?: string | null; narrationStepKnown?: boolean };
    return running.narration === messageId && running.narrationStepKnown !== true ? "pending" : "running";
  };

  readonly keepChannelTurnAnswers: TurnLoop["keepChannelTurnAnswers"] = (turnId) => {
    this.#ts.keepChannelTurnAnswers(turnId);
    if (this.#disabled || (!this.#isRust(turnId) && !this.#quietChannel.has(turnId))) return;
    // Shown at once; the engine gets it after the operations queued before it.
    bounded(this.#keptAnswers, turnId);
    void this.#enqueue(async () => {
      this.#take(await this.#rust.turns.keepChannelTurnAnswers(turnId), "keepChannelTurnAnswers");
      this.#keptAnswers.delete(turnId);
    });
  };

  /** `workingCodexChildren` over the engine's children (the same rule as the TypeScript loop), else the TS loop's. */
  readonly workingCodexChildren: TurnLoop["workingCodexChildren"] = (agentId, turnId) => {
    const parents = Object.values(this.#codexChildren);
    const turnIds = new Set(
      parents.filter((parent) => parent.agentId === agentId && !(parent.turnId in this.#running)).map((p) => p.turnId),
    );
    if (!turnIds.has(turnId)) return this.#ts.workingCodexChildren(agentId, turnId);
    const children: Array<{ threadId: string; turnId: string; client: AgentClient }> = [];
    for (const [threadId, parent] of Object.entries(this.#codexChildren)) {
      const child = this.#codexChildTurns[threadId];
      const client = child ? this.#clients.get(child.clientId) : undefined;
      if (turnIds.has(parent.turnId) && child && client) children.push({ threadId, turnId: child.turnId, client });
    }
    return children.some((child) => this.#codexChildren[child.threadId]?.turnId === turnId) ? children : [];
  };

  readonly codexSubagentParent: TurnLoop["codexSubagentParent"] = (childThreadId) =>
    this.#codexChildren[childThreadId] ?? this.#ts.codexSubagentParent(childThreadId);

  // ------------------------------------------------------------------ effects

  /**
   * The provider process of `client` ended: the engine ends its turns (in the queue, after the events before it), then
   * the TypeScript loop ends its own. If the engine cannot, its turns of that client are handed over first.
   */
  readonly interruptTurnsOf: TurnLoop["interruptTurnsOf"] = (client, options = {}) =>
    Effect.promise(async () => {
      const clientId = this.#clients.idOf(client);
      const owns = () =>
        Object.values(this.#running).some((turn) => turn.clientId === clientId) ||
        Object.values(this.#waiting).some((work) => work.clientId === clientId) ||
        Object.values(this.#codexChildTurns).some((child) => child.clientId === clientId);
      if (!this.#disabled && owns()) {
        const work = this.#enqueue(() =>
          this.#engineOperation("interruptTurnsOf", client, (ctx) =>
            this.#rust.turns.interruptTurnsOf(ctx, clientId, options.keepRecoverable === true, Date.now()),
          ).then((handled) => {
            if (handled) return;
            for (const [turnId, turn] of Object.entries(this.#running))
              if (turn.clientId === clientId) this.#handOver(turnId, "interrupt");
          }),
        );
        // Called from inside a port answer, waiting could hold the engine that is waiting for that answer.
        if (this.#rust.servingHostCalls === 0) await work;
      }
      await this.#runTs(this.#ts.interruptTurnsOf(client, options));
    });

  /** A turn whose provider can no longer end it: the loop that owns it settles it. */
  readonly settleOrphanedTurn: TurnLoop["settleOrphanedTurn"] = (agentId, threadId, turnId, terminal) =>
    Effect.promise(async () => {
      if (this.#disabled || !this.#isRust(turnId)) return this.#runTs(this.#ts.settleOrphanedTurn(agentId, threadId, turnId, terminal));
      const client = this.#clients.get(this.#running[turnId]?.clientId ?? "") ?? null;
      const work = this.#enqueue(async () => {
        const done = await this.#engineOperation("settleOrphanedTurn", client, (ctx) =>
          this.#rust.turns.settleOrphanedTurn({ ctx, agentId, threadId, turnId, terminal, now: Date.now() }),
        );
        if (done) return;
        this.#handOver(turnId, "settle");
        await this.#runTs(this.#ts.settleOrphanedTurn(agentId, threadId, turnId, terminal));
      });
      // Called from inside a port answer, waiting could hold the engine that is waiting for that answer.
      if (this.#rust.servingHostCalls === 0) await work;
    });

  /** One engine operation with its port context. `false` when the TypeScript loop has to do it (unsupported, or the
   * sidecar failed: then the route stops using it). */
  async #engineOperation(
    what: string,
    client: AgentClient | null,
    send: (ctx: string) => Promise<EngineReply>,
  ): Promise<boolean> {
    const ctx = `o${++this.#seq}`;
    const close = this.#ports.open(ctx, client);
    let reply: EngineReply;
    try {
      reply = await send(ctx);
    } catch (error) {
      logger.warn("The Rust turn engine failed; turns run on the TypeScript loop from now on.", { what, error });
      this.#disabled = true;
      return false;
    } finally {
      close();
    }
    if (reply.status === "unsupported") {
      this.#handedOver.set(reply.reason, (this.#handedOver.get(reply.reason) ?? 0) + 1);
      // Keep the pre-operation states for the hand-over; take the rest.
      this.#take({ ...reply, probe: reply.probe ? { ...reply.probe, states: undefined, running: undefined } : null }, what);
      return false;
    }
    this.#take(reply, what);
    return true;
  }

  readonly dispose: TurnLoop["dispose"] = () =>
    Effect.promise(async () => {
      if (!this.#disabled) {
        await this.#enqueue(async () => {
          this.#take(await this.#rust.turns.dispose(""), "dispose");
        });
      }
      this.#running = {};
      this.#completing.clear();
      this.#ended.clear();
      this.#failed.clear();
      this.#lastEventAt.clear();
      this.#waiting = {};
      this.#timings.clear();
      this.#states = {};
      this.#subagents = [];
      this.#processes = [];
      this.#codexChildren = {};
      this.#codexChildTurns = {};
      this.#checks.clear();
      this.#quietChannel.clear();
      this.#channelNotes = {};
      this.#keptAnswers.clear();
      this.#sectionSeq.clear();
      for (const running of this.#runningChecks.values()) running.abort();
      this.#runningChecks.clear();
      this.#rustTurns.clear();
      this.#tsTurns.clear();
      await this.#runTs(this.#ts.dispose());
    });

  /** Stop answering the engine's port calls and listening to it (end of the service). */
  close(): void {
    for (const running of this.#runningChecks.values()) running.abort();
    this.#runningChecks.clear();
    this.#stopServing();
    this.#stopChanged();
    this.#stopConnection();
  }
}
