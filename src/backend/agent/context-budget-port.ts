import { Effect } from "effect";
import type { BudgetReply, BudgetView, RustRuntime } from "../../main/rust-bridge/runtime";
import type {
  BudgetPhase,
  BudgetUsage,
  ClientCaps,
  CompactionStatus,
  ContextBudgetState,
  DeadlineAction,
  TokenComparison,
} from "./context-budget";

// The context budget as Effects, so that `ContextCompaction` is written once for both owners of the state:
// the TypeScript `ContextBudgetState` (default) and the Rust runtime (flag CODEBOT_RUST_RUNTIME, off by default).
// The Rust runtime owns the budgets while the flag is on; the two never run together.
//
// Every call that changes state is an Effect and answers `{ result, errors }`: `errors` are the codes the call emitted
// (`context_compaction_ineffective`, `_stopped`, `_failed`, `_timeout`), and the caller emits them in order.
// Reads that code consults synchronously (`isCompactionTurn` in the streaming path, `heldThreads` in the drain checks)
// stay synchronous: the Rust port answers them from a copy that every reply refreshes (`views`).
// Known limit of that copy: a read made while a write is still in flight sees the state before the write. The calls are
// sent in order, one at a time, so two writes never overtake each other.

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

export function rustBudget(rust: RustRuntime): BudgetPort {
  const views = new Map<string, BudgetView>();
  // One call at a time, in the order of the Effects: the sidecar may run requests side by side.
  let tail: Promise<unknown> = Promise.resolve();

  const send = <Result>(call: () => Promise<BudgetReply<Result>>): Effect.Effect<BudgetResult<Result>> =>
    Effect.promise(() => {
      const next = tail.then(async () => {
        const reply = await call();
        for (const [threadId, view] of Object.entries(reply.views ?? {})) {
          if (view === null) views.delete(threadId);
          else views.set(threadId, view);
        }
        return { result: reply.result, errors: reply.errors };
      });
      tail = next.catch(() => undefined);
      return next;
    });
  const view = (threadId: string) => views.get(threadId);
  const dropHolds = (threadIds: readonly string[]) => {
    for (const threadId of threadIds) {
      const held = views.get(threadId);
      if (held) views.set(threadId, { ...held, heldBy: null });
    }
  };

  return {
    phase: (threadId) => view(threadId)?.phase ?? null,
    generation: (threadId) => view(threadId)?.generation ?? 0,
    requested: (threadId) => view(threadId)?.heldBy != null,
    isCompactionTurn: (threadId, turnId) => view(threadId)?.turnId === turnId,
    heldThreads: (agentId) => [...views].filter(([, held]) => held.heldBy === agentId).map(([threadId]) => threadId),
    usedPercent: (threadId) => view(threadId)?.usedPercent ?? null,
    usedTokens: (threadId) => view(threadId)?.usedTokens ?? null,
    contextInputCharacters: (threadId) => view(threadId)?.inputCharacters ?? 120_000,
    updateBudget: (threadId, usedTokens, contextWindow) =>
      send(() => rust.budget.updateBudget(threadId, usedTokens, contextWindow)),
    observeUsage: (threadId, usage) =>
      send(() =>
        rust.budget.observeUsage(threadId, {
          usedTokens: usage.usedTokens,
          windowTokens: usage.windowTokens,
          nativeManaged: usage.nativeManaged,
          ...(usage.autoCompactAt === null ? {} : { autoCompactAt: usage.autoCompactAt }),
          estimated: usage.estimated,
        }),
      ),
    observeCompaction: (threadId, status, comparison) =>
      send(() => rust.budget.observeCompaction(threadId, status, comparison)),
    abandonCompaction: (threadId) => send(() => rust.budget.abandonCompaction(threadId)),
    beginTurn: (threadId) => send(() => rust.budget.beginTurn(threadId)),
    retrying: (threadId) => send(() => rust.budget.retrying(threadId)),
    expectInput: (threadId, characters) => send(() => rust.budget.expectInput(threadId, characters)),
    repeatsCompaction: (threadId) => send(() => rust.budget.repeatsCompaction(threadId)),
    reserve: (args) =>
      send(() =>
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
    dropReservation: (agentId, threadId, turnId) => send(() => rust.budget.dropReservation(agentId, threadId, turnId)),
    clearHoldTurn: (threadId) => send(() => rust.budget.clearHoldTurn(threadId)),
    claimTurn: (agentId, threadId, turnId) => send(() => rust.budget.claimTurn(agentId, threadId, turnId)),
    markCompacted: (threadId) => send(() => rust.budget.markCompacted(threadId)),
    rememberUsed: (threadId) => send(() => rust.budget.rememberUsed(threadId)),
    countFailure: (threadId) => send(() => rust.budget.countFailure(threadId)),
    finish: (agentId, threadId, completed) => send(() => rust.budget.finish(agentId, threadId, completed)),
    deadlineExpired: (agentId, threadId) => send(() => rust.budget.deadlineExpired(agentId, threadId)),
    abandon: (agentId, threadId) => send(() => rust.budget.abandon(agentId, threadId)),
    release: (agentId, threadId) => send(() => rust.budget.release(agentId, threadId)),
    replayUsageWhileCompacting: (threadId) => send(() => rust.budget.replayUsageWhileCompacting(threadId)),
    rotated: (threadId, next, compactedTokens) => send(() => rust.budget.rotated(threadId, next, compactedTokens)),
    forgetThread: (threadId) => send(() => rust.budget.forgetThread(threadId)),
    endThread: (threadId) => send(() => rust.budget.endThread(threadId)),
    forgetAgent: (agentId) =>
      send(() => rust.budget.forgetAgent(agentId)).pipe(
        Effect.tap(({ result }) => Effect.sync(() => dropHolds(result))),
      ),
    reset: () => send(() => rust.budget.reset()).pipe(Effect.tap(() => Effect.sync(() => views.clear()))),
  };
}
