// biome-ignore-all lint/plugin: the route joins the Rust engine's JSON (port calls, probes, handed-over turns) to the app objects of the TypeScript loop, in the shapes that the recorded fixtures pin.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: that JSON goes to typed app methods, which get the same values from the TypeScript loop.
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import type { AgentSummary } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Cause, Effect, Exit } from "effect";
import type { EngineReply, EngineSource, RustRuntime, StartedCheck, TurnProbe } from "../../main/rust-bridge/runtime";
import type { AgentClient } from "../agent-client";
import { decodeAccountLoginCompletedResult } from "../protocol";
import { readCapturedSteps } from "./handoff-tool-steps";
import { ClientIds, HostPortServer, isSnapshotJson, replaceInPlace } from "./rust-host-ports";
import { type SkillLoad, skillLoadTokens } from "./skill-loads";
import type { DeliveryStart, HandedOverTurn, TurnLifecycle, TurnLifecycleOptions, TurnTiming } from "./turn-lifecycle";
import { collectProviderUsage } from "./usage-collection";
import { codexSandboxMode } from "./workspace-sandbox";

const logger = createCodeBotLogger("rust-turn-route");

function rtw3Id(value: object | undefined | null): number {
  const g = globalThis as unknown as { __rtw3?: { ids: WeakMap<object, number>; next: number } };
  g.__rtw3 ??= { ids: new WeakMap(), next: 1 };
  if (!value) return 0;
  let id = g.__rtw3.ids.get(value);
  if (id === undefined) {
    id = g.__rtw3.next++;
    g.__rtw3.ids.set(value, id);
  }
  return id;
}
function rtw3Shape(snapshot: { activeTurnId?: unknown; messages?: unknown } | undefined | null) {
  const messages = Array.isArray(snapshot?.messages) ? (snapshot?.messages as { id?: string }[]) : [];
  return {
    id: rtw3Id(snapshot as object),
    active: snapshot?.activeTurnId ?? null,
    n: messages.length,
    tail: messages.slice(-3).map((m) => m.id),
    notice: messages.some((m) => typeof m.id === "string" && m.id.endsWith(":memory-changes")),
  };
}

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
  | "afterEarlierEvents"
  | "quietChannelTurn"
  | "channelNote"
  | "keepChannelTurnAnswers"
  | "workingCodexChildren"
  | "codexSubagentParent"
> & {
  settleOrphanedTurn(
    agentId: string,
    threadId: string | null,
    turnId: string,
    terminal: "failed" | "interrupted",
  ): Effect.Effect<void>;
  requestNoUpdate(
    agentId: string,
    threadId: string,
    turnId: string,
    channelRun?: boolean,
  ): Effect.Effect<ReturnType<TurnLifecycle["requestNoUpdate"]>>;
  reportRoutineFailure(agentId: string, turnId: string, reason: string, channelRun?: boolean): Effect.Effect<boolean>;
};

export function typeScriptTurnLoop(ts: TurnLifecycle): TurnLoop {
  const own = {
    requestNoUpdate: ((agentId, threadId, turnId, channelRun) =>
      Effect.sync(() =>
        ts.requestNoUpdate(agentId, threadId, turnId, channelRun),
      )) satisfies TurnLoop["requestNoUpdate"],
    reportRoutineFailure: ((agentId, turnId, reason, channelRun) =>
      Effect.sync(() =>
        ts.reportRoutineFailure(agentId, turnId, reason, channelRun),
      )) satisfies TurnLoop["reportRoutineFailure"],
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
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

export function turnIdOf(params: unknown): string | null {
  const p = record(params);
  return text(p?.turnId) ?? text(record(p?.turn)?.id);
}

function withSetAt(args: unknown[], index: number): unknown[] {
  const value = args[index];
  if (!Array.isArray(value)) return args;
  const adapted = [...args];
  adapted[index] = new Set(value);
  return adapted;
}

function liveMessage(snapshot: unknown, message: unknown): unknown {
  const id = text(record(message)?.id);
  const messages = record(snapshot)?.messages;
  if (id === null || !Array.isArray(messages)) return message;
  return messages.find((candidate) => record(candidate)?.id === id) ?? message;
}

function countUp<K>(counts: Map<K, number>, key: K): void {
  counts.set(key, (counts.get(key) ?? 0) + 1);
}

function countDown<K>(counts: Map<K, number>, key: K): void {
  const left = (counts.get(key) ?? 0) - 1;
  if (left > 0) counts.set(key, left);
  else counts.delete(key);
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
  ts: TurnLifecycle;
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
  #running: NonNullable<TurnProbe["running"]> = {};
  readonly #starting = new Map<string, number>();
  readonly #queuedFrom = new Map<AgentClient, number>();
  readonly #queuedStarts = new Map<string, number>();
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
  readonly #sectionSeq = new Map<string, number>();
  readonly #keptAnswers = new Set<string>();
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
    const { conversation, store, hooks, mailboxSync } = options.deps;
    const liveSnapshot = (snapshot: { agentId: string; threadId: string | null }) =>
      conversation.ensureSnapshot(snapshot.agentId, snapshot.threadId) as unknown as Record<string, unknown>;
    this.#ports = new HostPortServer({
      deps: { ...options.deps, fileHistory: options.ts.fileHistory } as unknown as Record<string, unknown>,
      clients: this.#clients,
      liveSnapshot,
      snapshotCopies: ["conversation.emitConversation"],
      adapt: {
        "hooks.attachAnswerFiles": ([agentId, snapshot, answer, paths]) => [
          agentId,
          snapshot,
          liveMessage(snapshot, answer),
          paths,
        ],
        "mailbox.answerFailedRequest": (args) => [
          args[0],
          (taskId: string) => hooks.taskOpen(taskId),
          (id: string) => store.has(id),
          args[3] === true,
          args[4] === true,
        ],
        "mailbox.awaitsTeammate": (args) => withSetAt(args, 2),
        "mailbox.heldByTask": (args) => withSetAt(args, 2),
        "mailbox.hasAgentMessageFromTurnTo": (args) => withSetAt(args, 3),
        "mailbox.hasAgentReplyOrRequestFromTurnTo": (args) => withSetAt(args, 3),
        "providers.completeCodexLogin": ([params, source]) => [params, source, decodeAccountLoginCompletedResult],
        "hooks.emitError": (args) => args.map((arg, index) => (index > 0 && arg === null ? undefined : arg)),
        "instructions.finishTurn": ([agentId, turnId, workspace]) => [agentId, turnId, workspace ?? undefined],
      },
      special: {
        "conversation.$putSnapshot": ([agentId, threadId, snapshot]) => {
          const live = conversation.ensureSnapshot(agentId as string, threadId as string);
          logger.info("RTW3-DIAG put", {
            live: rtw3Shape(live as never),
            arg: rtw3Shape(snapshot as never),
            same: snapshot === live,
          });
          if (snapshot !== live && isSnapshotJson(snapshot))
            replaceInPlace(live as unknown as Record<string, unknown>, snapshot as unknown as Record<string, unknown>);
          return null;
        },
        "conversation.emitConversation": ([copy, eventType, detail]) => {
          if (!isSnapshotJson(copy))
            throw new Error("The engine sent conversation.emitConversation without a snapshot.");
          const queued = copy as unknown as Record<string, unknown>;
          logger.info("RTW3-DIAG deferred emit", {
            live: rtw3Shape(liveSnapshot(copy) as never),
            queued: rtw3Shape(copy as never),
            eventType,
          });
          conversation.emitConversation(
            liveSnapshot(copy) as unknown as Parameters<typeof conversation.emitConversation>[0],
            typeof eventType === "string" ? eventType : undefined,
            detail ?? { activeTurnId: queued.activeTurnId, messageCount: copy.messages.length },
          );
          return null;
        },
        "conversation.publishConversation": ([snapshot, signature]) => {
          conversation.publishConversation(
            snapshot as Parameters<typeof conversation.publishConversation>[0],
            typeof signature === "string" ? signature : undefined,
          );
          return null;
        },
        "mailboxSync.syncDeliveryMessage": ([snapshot, deliveryId]) => {
          mailboxSync.syncDeliveryMessage(
            snapshot as Parameters<typeof mailboxSync.syncDeliveryMessage>[0],
            deliveryId as string,
          );
          return snapshot;
        },
        "mailboxSync.syncMailboxMessages": ([snapshot]) => {
          mailboxSync.syncMailboxMessages(snapshot as Parameters<typeof mailboxSync.syncMailboxMessages>[0]);
          return snapshot;
        },
        "conversation.$currentSnapshot": ([agentId, threadId]) =>
          conversation.ensureSnapshot(agentId as string, threadId as string),
        "handoffToolSteps.readCapturedSteps": ([source, threadId, turnId]) =>
          readCapturedSteps(source as AgentClient, threadId as string, (turnId as string | null) ?? undefined).pipe(
            Effect.timeout("2 seconds"),
          ),
        "skillLoads.skillLoadTokens": ([load, place]) =>
          skillLoadTokens(load as SkillLoad, place as Parameters<typeof skillLoadTokens>[1]),
        "workspaceSandbox.codexSandboxMode": ([agent]) =>
          codexSandboxMode(agent as Parameters<typeof codexSandboxMode>[0]),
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
    this.#stopServing = this.#rust.serveHost("turns", (call) => {
      logger.info("RTW3-DIAG host", { name: call.name, ctx: call.ctx });
      return this.#ports.handle(call);
    });
    this.#stopChanged = this.#rust.onTurnsChanged((payload) => {
      if (payload.reply) this.#take(payload.reply, payload.cause);
      if (payload.error)
        logger.warn("A Rust turn timer or finish check failed.", { cause: payload.cause, error: payload.error });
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

  handedOver(): ReadonlyMap<string, number> {
    return this.#handedOver;
  }

  get fileHistory(): TurnLifecycle["fileHistory"] {
    return this.#ts.fileHistory;
  }

  #enqueue(work: () => Promise<void>): Promise<void> {
    const next = this.#queue.then(work).catch((error: unknown) => {
      logger.error("A turn event failed.", { error });
    });
    this.#queue = next;
    return next;
  }

  #enqueueResult<T>(work: () => Promise<T>): Promise<T> {
    const result = this.#queue.then(work);
    this.#queue = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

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
    return threadId && this.#engineKeeps(method, threadId, agentId, p) ? "rust" : "ts";
  }

  #engineKeeps(
    method: string,
    threadId: string,
    agentId: string | undefined,
    params: Record<string, unknown> | null,
  ): boolean {
    if (Object.values(this.#running).some((turn) => turn.threadId === threadId)) return true;
    if (method === "codebot/background-work") return threadId in this.#waiting;
    if (method !== "codebot/background-process") return false;
    const processId = text(record(params?.process)?.id);
    return (
      processId !== null &&
      this.#processes.some((entry) => {
        const process = record(entry);
        return process?.id === processId && process.agentId === agentId;
      })
    );
  }

  #failOver(what: string, error: unknown): void {
    logger.warn("The Rust turn engine failed; turns run on the TypeScript loop from now on.", { what, error });
    this.#disabled = true;
    for (const turnId of Object.keys(this.#running)) this.#handOver(turnId, "engineFailed");
  }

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
        for (const [turnId, running] of this.#runningChecks)
          if (!this.#checks.has(turnId)) {
            this.#runningChecks.delete(turnId);
            running.abort();
          }
      }
    }
    for (const check of reply.checks ?? []) this.#startCheck(check);
    for (const failure of reply.quietFailures ?? [])
      logger.warn("A port call of the Rust turn loop failed.", { what, failure });
    if (reply.status === "failed")
      logger.warn("The Rust turn loop failed an operation.", { what, message: reply.message });
    return reply;
  }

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
    await new Promise<void>((resolve) => this.#ts.afterEarlierEvents(resolve));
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
        ? await this.#rust.turns.handleNotification({
            ctx,
            notification: body,
            source: this.#source(client),
            now: Date.now(),
          })
        : await this.#rust.turns.handleStreamingDelta({ ctx, notification: body, now: Date.now() });
    } catch (error) {
      this.#failOver(notification.method, error);
      return runTs();
    } finally {
      close();
    }
    const turnId = turnIdOf(notification.params);
    if (reply.status === "unsupported") {
      if (turnId) this.#handOver(turnId, reply.reason);
      else this.#handedOver.set(reply.reason, (this.#handedOver.get(reply.reason) ?? 0) + 1);
      this.#take(
        { ...reply, probe: reply.probe ? { ...reply.probe, states: undefined } : reply.probe },
        notification.method,
      );
      if (turnId) {
        delete this.#running[turnId];
        delete this.#states[turnId];
      }
      return runTs();
    }
    this.#take(reply, notification.method);
    if (notification.method === "turn/completed" || notification.method === "turn/started")
      logger.info("RTW3-DIAG reply", {
        method: notification.method,
        turnId,
        running: Object.keys(this.#running),
        ended: turnId ? this.#ended.has(turnId) : null,
        completing: turnId ? this.#completing.has(turnId) : null,
      });
    if (turnId && notification.method === "turn/started" && turnId in this.#running && !this.#rustTurns.has(turnId)) {
      bounded(this.#rustTurns, turnId);
      logger.info("A turn runs on the Rust turn engine.", { turnId });
    }
  }

  readonly handleNotification: TurnLoop["handleNotification"] = (notification, source) => {
    const starting = this.#noteStart(notification);
    const queuedStart = notification.method === "turn/started" ? turnIdOf(notification.params) : null;
    countUp(this.#queuedFrom, source);
    if (queuedStart) countUp(this.#queuedStarts, queuedStart);
    return Effect.promise(() =>
      this.#enqueue(() =>
        this.#route(notification, source).finally(() => {
          if (starting) this.#starting.delete(starting);
          countDown(this.#queuedFrom, source);
          if (queuedStart) countDown(this.#queuedStarts, queuedStart);
        }),
      ),
    );
  };

  #noteStart(notification: Notification): string | null {
    if (notification.method !== "turn/started") return null;
    const params = record(notification.params);
    const threadId = text(params?.threadId);
    const turnId = text(record(params?.turn)?.id);
    if (!threadId || !turnId || this.#starting.has(turnId)) return null;
    if (!this.#deps.conversation.agentForThread(threadId) || this.#deps.compaction.requested(threadId)) return null;
    this.#starting.set(turnId, Date.now());
    for (const oldest of this.#starting.keys()) {
      if (this.#starting.size <= OWNER_LIMIT) break;
      this.#starting.delete(oldest);
    }
    return turnId;
  }

  readonly handleStreamingDelta: TurnLoop["handleStreamingDelta"] = (notification) => {
    void this.#enqueue(() => this.#route(notification, null));
  };

  readonly afterEarlierEvents: TurnLoop["afterEarlierEvents"] = (run) => {
    void this.#enqueue(async () => this.#ts.afterEarlierEvents(run));
  };

  readonly failedTurns: TurnLoop["failedTurns"] = () => {
    const merged = new Map(this.#ts.failedTurns());
    for (const [agentId, turnId] of this.#failed) merged.set(agentId, turnId);
    return merged;
  };

  readonly turnStartedAt: TurnLoop["turnStartedAt"] = (turnId) =>
    this.#running[turnId]?.startedAt ?? this.#ts.turnStartedAt(turnId) ?? this.#starting.get(turnId) ?? null;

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
    return work.slice(-INPUT_LIMITS.agents);
  };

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

  readonly continuesAfterProviderExit: TurnLoop["continuesAfterProviderExit"] = (agentId, turnId, deliveryIds) =>
    this.#ts.continuesAfterProviderExit(agentId, turnId, deliveryIds);

  #turnOperation<A>(
    turnId: string,
    what: string,
    ts: () => A,
    send: (ctx: string) => Promise<EngineReply<A>>,
  ): Effect.Effect<A> {
    return Effect.promise(async () => {
      if (this.#disabled || !this.#isRust(turnId)) return ts();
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
    bounded(this.#keptAnswers, turnId);
    void this.#enqueue(async () => {
      this.#take(await this.#rust.turns.keepChannelTurnAnswers(turnId), "keepChannelTurnAnswers");
      this.#keptAnswers.delete(turnId);
    });
  };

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

  readonly interruptTurnsOf: TurnLoop["interruptTurnsOf"] = (client, options = {}) =>
    Effect.promise(async () => {
      const clientId = this.#clients.idOf(client);
      const owns = () =>
        Object.values(this.#running).some((turn) => turn.clientId === clientId) ||
        Object.values(this.#waiting).some((work) => work.clientId === clientId) ||
        Object.values(this.#codexChildTurns).some((child) => child.clientId === clientId);
      const interruptEngine = () =>
        this.#engineOperation("interruptTurnsOf", client, (ctx) =>
          this.#rust.turns.interruptTurnsOf(ctx, clientId, options.keepRecoverable === true, Date.now()),
        ).then((handled) => {
          if (handled) return;
          for (const [turnId, turn] of Object.entries(this.#running))
            if (turn.clientId === clientId) this.#handOver(turnId, "interrupt");
        });
      if (this.#queuedFrom.has(client)) {
        const work = this.#enqueue(async () => {
          if (!this.#disabled && owns()) await interruptEngine();
          await this.#runTs(this.#ts.interruptTurnsOf(client, options));
        });
        if (this.#rust.servingHostCalls === 0) await work;
        return;
      }
      if (!this.#disabled && owns()) {
        const work = this.#enqueue(interruptEngine);
        if (this.#rust.servingHostCalls === 0) await work;
      }
      await this.#runTs(this.#ts.interruptTurnsOf(client, options));
    });

  readonly settleOrphanedTurn: TurnLoop["settleOrphanedTurn"] = (agentId, threadId, turnId, terminal) =>
    Effect.promise(async () => {
      logger.info("RTW3-DIAG settle", {
        turnId,
        terminal,
        isRust: this.#isRust(turnId),
        ended: this.#ended.has(turnId),
        completing: this.#completing.has(turnId),
        running: turnId in this.#running,
        queuedStart: this.#queuedStarts.has(turnId),
      });
      const settleTs = () => this.#runTs(this.#ts.settleOrphanedTurn(agentId, threadId, turnId, terminal));
      const clientOfTurn = () => this.#clients.get(this.#running[turnId]?.clientId ?? "") ?? null;
      const settleEngine = async (client: AgentClient | null) => {
        const done = await this.#engineOperation("settleOrphanedTurn", client, (ctx) =>
          this.#rust.turns.settleOrphanedTurn({ ctx, agentId, threadId, turnId, terminal, now: Date.now() }),
        );
        if (done) return;
        this.#handOver(turnId, "settle");
        await settleTs();
      };
      if (this.#queuedStarts.has(turnId)) {
        const work = this.#enqueue(() =>
          this.#disabled || !this.#isRust(turnId) ? settleTs() : settleEngine(clientOfTurn()),
        );
        if (this.#rust.servingHostCalls === 0) await work;
        return;
      }
      if (this.#disabled || !this.#isRust(turnId)) return settleTs();
      const client = clientOfTurn();
      const work = this.#enqueue(() => settleEngine(client));
      if (this.#rust.servingHostCalls === 0) await work;
    });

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
      this.#failOver(what, error);
      return false;
    } finally {
      close();
    }
    if (reply.status === "unsupported") {
      this.#handedOver.set(reply.reason, (this.#handedOver.get(reply.reason) ?? 0) + 1);
      this.#take(
        { ...reply, probe: reply.probe ? { ...reply.probe, states: undefined, running: undefined } : null },
        what,
      );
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

  close(): void {
    for (const running of this.#runningChecks.values()) running.abort();
    this.#runningChecks.clear();
    this.#stopServing();
    this.#stopChanged();
    this.#stopConnection();
  }
}
