import { Effect } from "effect";
import type { BudgetReply, BudgetView, RustRuntime } from "../../main/rust-bridge/runtime";
import {
  type BudgetPhase,
  type BudgetUsage,
  type ClientCaps,
  type CompactionStatus,
  ContextBudgetState,
  type DeadlineAction,
  type TokenComparison,
} from "./context-budget";
import type { TurnEventGate } from "./turn-event-gate";

// The context budget as Effects, so that `ContextCompaction` is written once for both owners of the state:
// the TypeScript `ContextBudgetState` (default) and the Rust runtime (flag CODEBOT_RUST_RUNTIME, off by default).
// The Rust runtime owns the budgets while the flag is on; the two never run together.
//
// Every call that changes state is an Effect and answers `{ result, errors }`: `errors` are the codes the call emitted
// (`context_compaction_ineffective`, `_stopped`, `_failed`, `_timeout`), and the caller emits them in order.
// Reads that code consults synchronously (`isCompactionTurn` in the streaming path, `heldThreads` in the drain checks)
// stay synchronous: the Rust port answers them from a copy that every reply refreshes (`views`).
// Read-your-writes: the Rust port keeps a TypeScript shadow `ContextBudgetState` next to the copy. Every write is applied to
// the shadow synchronously at the moment it is sent. While at least one write is in flight, the synchronous reads answer
// from the shadow, so they never see state older than a write that was already sent. When no write is in flight, the reads
// answer from the copy that the replies refreshed, so the reply of Rust always wins over what the shadow expected.
// The calls are sent in order, one at a time, so two writes never overtake each other.

export interface BudgetResult<Result> {
  result: Result;
  errors: string[];
}

export interface BudgetPort {
  // synchronous reads
  phase(threadId: string): BudgetPhase | null;
  /** 0 when there is no budget. Changes when the budget object is created again. */
  generation(threadId: string): number;
  requested(threadId: string): boolean;
  isCompactionTurn(threadId: string, turnId: string): boolean;
  heldThreads(agentId: string): string[];
  usedPercent(threadId: string): number | null;
  usedTokens(threadId: string): number | null;
  contextInputCharacters(threadId: string): number;
  // state changes
  updateBudget(
    threadId: string,
    usedTokens: number | null,
    contextWindow: number | null,
  ): Effect.Effect<BudgetResult<null>>;
  observeUsage(threadId: string, usage: BudgetUsage): Effect.Effect<BudgetResult<null>>;
  observeCompaction(
    threadId: string,
    status: CompactionStatus,
    comparison: TokenComparison,
  ): Effect.Effect<BudgetResult<null>>;
  abandonCompaction(threadId: string): Effect.Effect<BudgetResult<null>>;
  beginTurn(threadId: string): Effect.Effect<BudgetResult<null>>;
  retrying(threadId: string): Effect.Effect<BudgetResult<boolean>>;
  expectInput(threadId: string, characters: number): Effect.Effect<BudgetResult<null>>;
  repeatsCompaction(threadId: string): Effect.Effect<BudgetResult<boolean>>;
  reserve(args: {
    agentId: string;
    threadId: string;
    manual: boolean;
    turnId: string | null;
    hasReason: boolean;
    client: ClientCaps | null;
    rotatesSession: boolean;
  }): Effect.Effect<BudgetResult<boolean>>;
  dropReservation(agentId: string, threadId: string, turnId: string): Effect.Effect<BudgetResult<null>>;
  clearHoldTurn(threadId: string): Effect.Effect<BudgetResult<null>>;
  claimTurn(agentId: string, threadId: string, turnId: string): Effect.Effect<BudgetResult<boolean>>;
  markCompacted(threadId: string): Effect.Effect<BudgetResult<null>>;
  rememberUsed(threadId: string): Effect.Effect<BudgetResult<null>>;
  countFailure(threadId: string): Effect.Effect<BudgetResult<null>>;
  finish(agentId: string, threadId: string, completed: boolean): Effect.Effect<BudgetResult<null>>;
  deadlineExpired(agentId: string, threadId: string): Effect.Effect<BudgetResult<DeadlineAction>>;
  abandon(agentId: string, threadId: string): Effect.Effect<BudgetResult<null>>;
  release(agentId: string, threadId: string): Effect.Effect<BudgetResult<null>>;
  replayUsageWhileCompacting(threadId: string): Effect.Effect<BudgetResult<null>>;
  rotated(threadId: string, next: string, compactedTokens: number | null): Effect.Effect<BudgetResult<null>>;
  forgetThread(threadId: string): Effect.Effect<BudgetResult<null>>;
  endThread(threadId: string): Effect.Effect<BudgetResult<null>>;
  forgetAgent(agentId: string): Effect.Effect<BudgetResult<string[]>>;
  reset(): Effect.Effect<BudgetResult<null>>;
}

export function typeScriptBudget(state: ContextBudgetState): BudgetPort {
  const run = <Result>(change: () => Result): Effect.Effect<BudgetResult<Result>> =>
    Effect.sync(() => {
      const result = change();
      return { result, errors: state.takeErrors() };
    });
  const none = (change: () => void) =>
    run(() => {
      change();
      return null;
    });
  return {
    phase: (threadId) => state.phase(threadId),
    generation: (threadId) => state.generation(threadId),
    requested: (threadId) => state.requested(threadId),
    isCompactionTurn: (threadId, turnId) => state.isCompactionTurn(threadId, turnId),
    heldThreads: (agentId) => state.heldThreads(agentId),
    usedPercent: (threadId) => state.usedPercent(threadId),
    usedTokens: (threadId) => state.usedTokens(threadId),
    contextInputCharacters: (threadId) => state.contextInputCharacters(threadId),
    updateBudget: (threadId, used, window) => none(() => state.updateBudget(threadId, used, window)),
    observeUsage: (threadId, usage) => none(() => state.observeUsage(threadId, usage)),
    observeCompaction: (threadId, status, comparison) =>
      none(() => state.observeCompaction(threadId, status, comparison)),
    abandonCompaction: (threadId) => none(() => state.abandonCompaction(threadId)),
    beginTurn: (threadId) => none(() => state.beginTurn(threadId)),
    retrying: (threadId) => run(() => state.retrying(threadId)),
    expectInput: (threadId, characters) => none(() => state.expectInput(threadId, characters)),
    repeatsCompaction: (threadId) => run(() => state.repeatsCompaction(threadId)),
    reserve: (args) =>
      run(() =>
        state.reserve(
          args.agentId,
          args.threadId,
          args.manual,
          args.turnId,
          args.hasReason,
          args.client,
          args.rotatesSession,
        ),
      ),
    dropReservation: (agentId, threadId, turnId) => none(() => state.dropReservation(agentId, threadId, turnId)),
    clearHoldTurn: (threadId) => none(() => state.clearHoldTurn(threadId)),
    claimTurn: (agentId, threadId, turnId) => run(() => state.claimTurn(agentId, threadId, turnId)),
    markCompacted: (threadId) => none(() => state.markCompacted(threadId)),
    rememberUsed: (threadId) => none(() => state.rememberUsed(threadId)),
    countFailure: (threadId) => none(() => state.countFailure(threadId)),
    finish: (agentId, threadId, completed) => none(() => state.finish(agentId, threadId, completed)),
    deadlineExpired: (agentId, threadId) => run(() => state.deadlineExpired(agentId, threadId)),
    abandon: (agentId, threadId) => none(() => state.abandon(agentId, threadId)),
    release: (agentId, threadId) => none(() => state.release(agentId, threadId)),
    replayUsageWhileCompacting: (threadId) => none(() => state.replayUsageWhileCompacting(threadId)),
    rotated: (threadId, next, compactedTokens) => none(() => state.rotated(threadId, next, compactedTokens)),
    forgetThread: (threadId) => none(() => state.forgetThread(threadId)),
    endThread: (threadId) => none(() => state.endThread(threadId)),
    forgetAgent: (agentId) => run(() => state.forgetAgent(agentId)),
    reset: () => none(() => state.reset()),
  };
}

export function rustBudget(rust: RustRuntime, gate?: TurnEventGate): BudgetPort {
  const views = new Map<string, BudgetView>();
  const shadow = new ContextBudgetState();
  const mirror = typeScriptBudget(shadow);
  let inFlight = 0;
  // Restart handling: `epoch` changes at every restart of the sidecar, `down` is true while it is away.
  let epoch = 0;
  let down = false;
  // One call at a time, in the order of the Effects: the sidecar may run requests side by side.
  let tail: Promise<unknown> = Promise.resolve();

  // `expected` applies the write to the shadow at send time (when the Effect runs, before the request is queued).
  // A write made before a restart is never sent to the new sidecar (it would be applied to state that was reset after
  // the shadow took it) and never sent twice: it answers with what the shadow computed, which is what Rust would say.
  const sendNow = <Result>(
    expected: Effect.Effect<BudgetResult<Result>>,
    call: () => Promise<BudgetReply<Result>>,
  ): Effect.Effect<BudgetResult<Result>> =>
    Effect.promise(() => {
      inFlight += 1;
      const sentIn = epoch;
      const fallback = Effect.runSync(expected);
      const next = tail.then(async () => {
        try {
          if (sentIn !== epoch) return fallback;
          const reply = await call();
          if (sentIn !== epoch) return fallback;
          for (const [threadId, view] of Object.entries(reply.views ?? {})) {
            if (view === null) views.delete(threadId);
            else views.set(threadId, view);
          }
          return { result: reply.result, errors: reply.errors };
        } catch (error) {
          if (sentIn !== epoch || down) return fallback;
          throw error;
        } finally {
          inFlight -= 1;
        }
      });
      tail = next.catch(() => undefined);
      return next;
    });
  const send = <Result>(
    expected: Effect.Effect<BudgetResult<Result>>,
    call: () => Promise<BudgetReply<Result>>,
  ): Effect.Effect<BudgetResult<Result>> => (gate ? gate.around(sendNow(expected, call)) : sendNow(expected, call));
  rust.onConnection((event) => {
    if (event === "lost") {
      down = true;
      return;
    }
    // restarted: reset BOTH sides to the same fresh state. The reset is queued first in the new epoch.
    epoch += 1;
    down = false;
    Effect.runSync(mirror.reset());
    views.clear();
    tail = tail.then(() => rust.budget.reset()).then(undefined, () => undefined);
  });
  const view = (threadId: string) => views.get(threadId);
  const pending = () => inFlight > 0;
  const dropHolds = (threadIds: readonly string[]) => {
    for (const threadId of threadIds) {
      const held = views.get(threadId);
      if (held) views.set(threadId, { ...held, heldBy: null });
    }
  };

  return {
    phase: (threadId) => (pending() ? mirror.phase(threadId) : (view(threadId)?.phase ?? null)),
    generation: (threadId) => (pending() ? mirror.generation(threadId) : (view(threadId)?.generation ?? 0)),
    requested: (threadId) => (pending() ? mirror.requested(threadId) : view(threadId)?.heldBy != null),
    isCompactionTurn: (threadId, turnId) =>
      pending() ? mirror.isCompactionTurn(threadId, turnId) : view(threadId)?.turnId === turnId,
    heldThreads: (agentId) =>
      pending()
        ? mirror.heldThreads(agentId)
        : [...views].filter(([, held]) => held.heldBy === agentId).map(([threadId]) => threadId),
    usedPercent: (threadId) => (pending() ? mirror.usedPercent(threadId) : (view(threadId)?.usedPercent ?? null)),
    usedTokens: (threadId) => (pending() ? mirror.usedTokens(threadId) : (view(threadId)?.usedTokens ?? null)),
    contextInputCharacters: (threadId) =>
      pending() ? mirror.contextInputCharacters(threadId) : (view(threadId)?.inputCharacters ?? 120_000),
    updateBudget: (threadId, usedTokens, contextWindow) =>
      send(mirror.updateBudget(threadId, usedTokens, contextWindow), () =>
        rust.budget.updateBudget(threadId, usedTokens, contextWindow),
      ),
    observeUsage: (threadId, usage) =>
      send(mirror.observeUsage(threadId, usage), () =>
        rust.budget.observeUsage(threadId, {
          usedTokens: usage.usedTokens,
          windowTokens: usage.windowTokens,
          nativeManaged: usage.nativeManaged,
          ...(usage.autoCompactAt === null ? {} : { autoCompactAt: usage.autoCompactAt }),
          estimated: usage.estimated,
        }),
      ),
    observeCompaction: (threadId, status, comparison) =>
      send(mirror.observeCompaction(threadId, status, comparison), () =>
        rust.budget.observeCompaction(threadId, status, comparison),
      ),
    abandonCompaction: (threadId) =>
      send(mirror.abandonCompaction(threadId), () => rust.budget.abandonCompaction(threadId)),
    beginTurn: (threadId) => send(mirror.beginTurn(threadId), () => rust.budget.beginTurn(threadId)),
    retrying: (threadId) => send(mirror.retrying(threadId), () => rust.budget.retrying(threadId)),
    expectInput: (threadId, characters) =>
      send(mirror.expectInput(threadId, characters), () => rust.budget.expectInput(threadId, characters)),
    repeatsCompaction: (threadId) =>
      send(mirror.repeatsCompaction(threadId), () => rust.budget.repeatsCompaction(threadId)),
    reserve: (args) =>
      send(mirror.reserve(args), () =>
        rust.budget.reserve({
          agentId: args.agentId,
          threadId: args.threadId,
          manual: args.manual,
          turnId: args.turnId,
          hasReason: args.hasReason,
          ...(args.client === null
            ? {}
            : {
                client: {
                  mode:
                    args.client.mode === "unsupported" || args.client.mode === undefined ? "none" : args.client.mode,
                  compactsOnDemand: args.client.compactsOnDemand,
                },
              }),
          rotatesSession: args.rotatesSession,
        }),
      ),
    dropReservation: (agentId, threadId, turnId) =>
      send(mirror.dropReservation(agentId, threadId, turnId), () =>
        rust.budget.dropReservation(agentId, threadId, turnId),
      ),
    clearHoldTurn: (threadId) => send(mirror.clearHoldTurn(threadId), () => rust.budget.clearHoldTurn(threadId)),
    claimTurn: (agentId, threadId, turnId) =>
      send(mirror.claimTurn(agentId, threadId, turnId), () => rust.budget.claimTurn(agentId, threadId, turnId)),
    markCompacted: (threadId) => send(mirror.markCompacted(threadId), () => rust.budget.markCompacted(threadId)),
    rememberUsed: (threadId) => send(mirror.rememberUsed(threadId), () => rust.budget.rememberUsed(threadId)),
    countFailure: (threadId) => send(mirror.countFailure(threadId), () => rust.budget.countFailure(threadId)),
    finish: (agentId, threadId, completed) =>
      send(mirror.finish(agentId, threadId, completed), () => rust.budget.finish(agentId, threadId, completed)),
    deadlineExpired: (agentId, threadId) =>
      send(mirror.deadlineExpired(agentId, threadId), () => rust.budget.deadlineExpired(agentId, threadId)),
    abandon: (agentId, threadId) =>
      send(mirror.abandon(agentId, threadId), () => rust.budget.abandon(agentId, threadId)),
    release: (agentId, threadId) =>
      send(mirror.release(agentId, threadId), () => rust.budget.release(agentId, threadId)),
    replayUsageWhileCompacting: (threadId) =>
      send(mirror.replayUsageWhileCompacting(threadId), () => rust.budget.replayUsageWhileCompacting(threadId)),
    rotated: (threadId, next, compactedTokens) =>
      send(mirror.rotated(threadId, next, compactedTokens), () => rust.budget.rotated(threadId, next, compactedTokens)),
    forgetThread: (threadId) => send(mirror.forgetThread(threadId), () => rust.budget.forgetThread(threadId)),
    endThread: (threadId) => send(mirror.endThread(threadId), () => rust.budget.endThread(threadId)),
    forgetAgent: (agentId) =>
      send(mirror.forgetAgent(agentId), () => rust.budget.forgetAgent(agentId)).pipe(
        Effect.tap(({ result }) => Effect.sync(() => dropHolds(result))),
      ),
    reset: () =>
      send(mirror.reset(), () => rust.budget.reset()).pipe(Effect.tap(() => Effect.sync(() => views.clear()))),
  };
}
