// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the store, the providers and the sidecar client.
import { readFileSync } from "node:fs";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { type BudgetView, createRustRuntime, RustRuntime } from "../../main/rust-bridge/runtime";
import { ContextBudgetState } from "./context-budget";
import { rustBudget, typeScriptBudget } from "./context-budget-port";
import { ContextCompaction } from "./context-compaction";

function compaction(errors: { code: string; agentId?: string | undefined }[], budget?: ReturnType<typeof rustBudget>) {
  const agent = { id: "a1", provider: "codex", threadId: "th" };
  return new ContextCompaction({
    store: { list: () => [agent], database: { activeProviderSession: () => null } } as never,
    providers: {
      clientForAgent: () => ({ contextCompaction: "request", provider: "codex" }),
      isReady: () => true,
    } as never,
    emitError: (code: string, _error: unknown, agentId?: string) => errors.push({ code, agentId }),
    scheduleDrain: () => {},
    rotateSession: (() => {}) as never,
    loadSession: (() => {}) as never,
    rotatesSession: () => true,
    isStopping: () => true,
    budget,
  });
}

interface TraceOp {
  op: string;
  thread: string;
  used?: number;
  window?: number;
  characters?: number;
  manual?: boolean;
  turnId?: string | null;
  status?: string;
  result?: unknown;
  errors: string[];
  view: { usedPercent: number | null; inputCharacters: number; held: boolean; compactionTurn: boolean };
}

// The traces were recorded from the class before it was split (crates/runtime/tools/record-fixtures.ts).
const traces = JSON.parse(
  readFileSync(new URL("../../../crates/runtime/tests/fixtures/budget_traces.json", import.meta.url), "utf8"),
) as { ops: TraceOp[] }[];

describe("the TypeScript budget port", () => {
  it("gives the recorded answers, errors and synchronous reads", () => {
    let checked = 0;
    for (const trace of traces) {
      const errors: { code: string }[] = [];
      const cc = compaction(errors);
      for (const op of trace.ops) {
        const before = errors.length;
        const run = <T>(effect: Effect.Effect<T>) => Effect.runSync(effect);
        let result: unknown;
        if (op.op === "updateBudget")
          run(
            cc.updateBudget(
              op.thread,
              { tokenUsage: { last: { totalTokens: op.used }, modelContextWindow: op.window } },
              "a1",
            ),
          );
        else if (op.op === "retrying") result = run(cc.retrying(op.thread));
        else if (op.op === "expectInput") run(cc.expectInput(op.thread, op.characters ?? 0));
        else if (op.op === "repeatsCompaction") result = run(cc.repeatsCompaction(op.thread));
        else if (op.op === "usedPercent") result = cc.usedPercent(op.thread);
        else if (op.op === "contextInputCharacters") result = cc.contextInputCharacters(op.thread);
        else if (op.op === "reserve") result = run(cc.reserve("a1", op.thread, op.manual, op.turnId ?? null));
        else if (op.op === "claimTurn") result = run(cc.claimTurn("a1", op.thread, "turn1"));
        else if (op.op === "markCompacted") run(cc.markCompacted(op.thread));
        else if (op.op === "finish") run(cc.finish("a1", op.thread, op.status ?? "failed"));
        else if (op.op === "dropReservation") run(cc.dropReservation("a1", op.thread, "turn1"));
        else if (op.op === "observeUsage") run(cc.observeUsage(op.thread, op.used ?? 0, op.window ?? 1, false, null));
        else if (op.op === "beginTurn") run(cc.beginTurn(op.thread));
        else throw new Error(`Unknown op ${op.op}`);
        if ("result" in op) expect(result).toEqual(op.result);
        expect(errors.slice(before).map(({ code }) => code)).toEqual(op.errors);
        expect(cc.usedPercent(op.thread)).toBe(op.view.usedPercent);
        expect(cc.contextInputCharacters(op.thread)).toBe(op.view.inputCharacters);
        expect(cc.heldThreads("a1").includes(op.thread)).toBe(op.view.held);
        expect(cc.isCompactionTurn(op.thread, "turn1")).toBe(op.view.compactionTurn);
        checked += 1;
      }
    }
    expect(checked).toBeGreaterThan(3000);
  });

  it("answers like the state it wraps", () => {
    const direct = new ContextBudgetState();
    const port = typeScriptBudget(new ContextBudgetState());
    const client = { mode: "request" as const, compactsOnDemand: false };
    direct.updateBudget("t", 800, 1000);
    Effect.runSync(port.updateBudget("t", 800, 1000));
    expect(
      Effect.runSync(
        port.reserve({
          agentId: "a",
          threadId: "t",
          manual: false,
          turnId: null,
          hasReason: false,
          client,
          rotatesSession: true,
        }),
      ).result,
    ).toBe(direct.reserve("a", "t", false, null, false, client, true));
    expect(port.phase("t")).toBe(direct.phase("t"));
    expect(port.heldThreads("a")).toEqual(direct.heldThreads("a"));
  });
});

describe("rustBudget", () => {
  function sidecar(replies: object) {
    const calls: { method: string; params: object }[] = [];
    const rpc = {
      async request(method: string, params: object = {}) {
        calls.push({ method, params });
        const reply = Object.entries(replies).find(([name]) => `runtime:contextBudget.${name}` === method)?.[1];
        return reply ?? { result: null, errors: [] };
      },
    } as never;
    return { calls, port: rustBudget(new RustRuntime(rpc)) };
  }

  it("sends each call in order and keeps only a copy of the views", async () => {
    const view = {
      phase: "requested",
      turnId: null,
      heldBy: "a1",
      usedPercent: 70,
      usedTokens: 700,
      inputCharacters: 2000,
      generation: 3,
    };
    const { calls, port } = sidecar({
      reserve: { result: true, errors: [], views: { t1: view } },
      claimTurn: { result: true, errors: [], views: { t1: { ...view, phase: "running", turnId: "turn1" } } },
      forgetAgent: { result: ["t1"], errors: [], views: {} },
    });
    expect(port.requested("t1")).toBe(false);
    const reserved = await Effect.runPromise(
      port.reserve({
        agentId: "a1",
        threadId: "t1",
        manual: true,
        turnId: null,
        hasReason: false,
        client: { mode: "unsupported", compactsOnDemand: false },
        rotatesSession: false,
      }),
    );
    expect(reserved.result).toBe(true);
    expect(port.requested("t1")).toBe(true);
    expect(port.heldThreads("a1")).toEqual(["t1"]);
    expect(port.usedPercent("t1")).toBe(70);
    expect(port.generation("t1")).toBe(3);
    await Effect.runPromise(port.claimTurn("a1", "t1", "turn1"));
    expect(port.isCompactionTurn("t1", "turn1")).toBe(true);
    expect(port.phase("t1")).toBe("running");
    await Effect.runPromise(port.forgetAgent("a1"));
    expect(port.heldThreads("a1")).toEqual([]);
    expect(calls.map(({ method }) => method)).toEqual([
      "runtime:contextBudget.reserve",
      "runtime:contextBudget.claimTurn",
      "runtime:contextBudget.forgetAgent",
    ]);
    expect(calls[0]?.params).toEqual({
      agentId: "a1",
      threadId: "t1",
      manual: true,
      turnId: null,
      hasReason: false,
      client: { mode: "none", compactsOnDemand: false },
      rotatesSession: false,
    });
  });

  it("makes ContextCompaction emit the codes the sidecar reports, in order", async () => {
    const { port } = sidecar({
      updateBudget: {
        result: null,
        errors: ["context_compaction_ineffective"],
        views: {
          t1: {
            phase: "idle",
            turnId: null,
            heldBy: null,
            usedPercent: 67,
            usedTokens: 670,
            inputCharacters: 2000,
            generation: 1,
          },
        },
      },
      finish: { result: null, errors: ["context_compaction_failed", "context_compaction_stopped"], views: {} },
    });
    const emitted: { code: string; agentId?: string | undefined }[] = [];
    const cc = compaction(emitted, port);
    await Effect.runPromise(
      cc.updateBudget("t1", { tokenUsage: { last: { totalTokens: 670 }, modelContextWindow: 1000 } }, "a1"),
    );
    await Effect.runPromise(cc.finish("a1", "t1", "failed"));
    expect(emitted).toEqual([
      { code: "context_compaction_ineffective", agentId: "a1" },
      { code: "context_compaction_failed", agentId: "a1" },
      { code: "context_compaction_stopped", agentId: "a1" },
    ]);
    expect(cc.usedPercent("t1")).toBe(67);
  });

  describe("read-your-writes", () => {
    const heldView = {
      phase: "requested" as const,
      turnId: null,
      heldBy: "a1",
      usedPercent: 70,
      usedTokens: 700,
      inputCharacters: 2000,
      generation: 1,
    };
    const reserveArgs = {
      agentId: "a1",
      threadId: "t1",
      manual: true,
      turnId: null,
      hasReason: false,
      client: { mode: "request", compactsOnDemand: false } as const,
      rotatesSession: false,
    };

    /** `Effect.runFork` starts the Effect synchronously (as the generators of the agent code do); the promise settles with its value. */
    function startNow<A>(effect: Effect.Effect<A>): Promise<A> {
      return new Promise((resolve) => {
        Effect.runFork(Effect.tap(effect, (value) => Effect.sync(() => resolve(value))));
      });
    }

    /** A sidecar whose `reserve` reply is held back until `release()` is called. */
    function heldSidecar(replyViews: Record<string, BudgetView>) {
      let release: () => void = () => undefined;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const rpc = {
        async request(method: string) {
          if (method === "runtime:contextBudget.reserve") {
            await gate;
            return { result: true, errors: [], views: replyViews };
          }
          return { result: null, errors: [], views: {} };
        },
      } as never;
      return { port: rustBudget(new RustRuntime(rpc)), release };
    }

    it("a read right after sending reserve sees the reservation before the reply arrives", async () => {
      const { port, release } = heldSidecar({ t1: heldView });
      expect(port.heldThreads("a1")).toEqual([]);
      await Effect.runPromise(port.updateBudget("t1", 700, 1000));
      const running = startNow(port.reserve(reserveArgs));
      // the request is sent and its reply is held back: the write is in flight
      expect(port.requested("t1")).toBe(true);
      expect(port.heldThreads("a1")).toEqual(["t1"]);
      expect(port.phase("t1")).toBe("requested");
      release();
      expect((await running).result).toBe(true);
      expect(port.heldThreads("a1")).toEqual(["t1"]);
    });

    it("the reply wins when it differs from what the overlay expected", async () => {
      // Rust answers that nothing is held (for example it refused): the settled copy must follow the reply.
      const { port, release } = heldSidecar({
        t1: { ...heldView, phase: "idle" as const, heldBy: null, generation: 7 },
      });
      await Effect.runPromise(port.updateBudget("t1", 700, 1000));
      const running = startNow(port.reserve(reserveArgs));
      expect(port.heldThreads("a1")).toEqual(["t1"]);
      release();
      await running;
      expect(port.heldThreads("a1")).toEqual([]);
      expect(port.requested("t1")).toBe(false);
      expect(port.phase("t1")).toBe("idle");
      expect(port.generation("t1")).toBe(7);
    });
  });
});

describe("sidecar restart", () => {
  type Listener = (status: string) => void;
  /** A fake sidecar that keeps the held threads in its own memory, like the real budget, and loses them when it dies. */
  function restartable() {
    const calls: string[] = [];
    const listeners = new Set<Listener>();
    const held = new Map<string, string>();
    let alive = true;
    let hold: { release(): void; reject(error: Error): void } | null = null;
    let holdNext = false;
    const viewOf = (threadId: string): BudgetView | null => {
      const agent = held.get(threadId);
      return agent === undefined
        ? null
        : {
            phase: "requested",
            turnId: null,
            heldBy: agent,
            usedPercent: 70,
            usedTokens: 700,
            inputCharacters: 2000,
            generation: 1,
          };
    };
    const client = {
      status: "ready",
      onStatus(listener: Listener) {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      async request(method: string, params: { agentId?: string; threadId?: string }) {
        if (!alive) throw new Error("sidecar is not ready");
        calls.push(method);
        if (method === "runtime:contextBudget.reserve") {
          if (holdNext) {
            holdNext = false;
            await new Promise<void>((release, reject) => {
              hold = { release, reject };
            });
          }
          held.set(params.threadId ?? "", params.agentId ?? "");
          return { result: true, errors: [], views: { [params.threadId ?? ""]: viewOf(params.threadId ?? "") } };
        }
        if (method === "runtime:contextBudget.reset") {
          held.clear();
          return { result: null, errors: [], views: {} };
        }
        return { result: null, errors: [], views: {} };
      },
    };
    const status = (next: string) => {
      for (const listener of listeners) listener(next);
    };
    return {
      client,
      calls,
      held,
      holdNextReserve: () => {
        holdNext = true;
      },
      die: () => {
        alive = false;
        held.clear();
        hold?.reject(new Error("sidecar exited"));
        status("restarting");
      },
      revive: () => {
        alive = true;
        status("ready");
      },
    };
  }
  const reserve = (agentId: string, threadId: string) => ({
    agentId,
    threadId,
    manual: true,
    turnId: null,
    hasReason: false,
    client: { mode: "request", compactsOnDemand: false } as const,
    rotatesSession: false,
  });
  const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 5));

  it("resets Rust and the shadow to the same fresh state, re-runs plan.init, and keeps reads correct", async () => {
    const fake = restartable();
    const runtime = createRustRuntime(fake.client as never, { CODEBOT_RUST_RUNTIME: "1" });
    if (!runtime) throw new Error("runtime expected");
    const port = rustBudget(runtime);
    await runtime.plan.init(5);
    await Effect.runPromise(port.updateBudget("t1", 700, 1000));
    await Effect.runPromise(port.reserve(reserve("a1", "t1")));
    expect(port.heldThreads("a1")).toEqual(["t1"]);
    expect(fake.held.get("t1")).toBe("a1");

    fake.die();
    await tick();
    fake.revive();
    await tick();

    // both sides are fresh and agree
    expect(fake.held.size).toBe(0);
    expect(port.heldThreads("a1")).toEqual([]);
    expect(port.requested("t1")).toBe(false);
    expect(port.phase("t1")).toBeNull();
    expect(fake.calls.filter((call) => call === "runtime:contextBudget.reset")).toHaveLength(1);
    expect(fake.calls.filter((call) => call === "runtime:planContinuation.init")).toHaveLength(2);
    // and they keep agreeing on the next writes
    await Effect.runPromise(port.updateBudget("t1", 700, 1000));
    await Effect.runPromise(port.reserve(reserve("a1", "t1")));
    expect(port.heldThreads("a1")).toEqual(["t1"]);
    expect(fake.held.get("t1")).toBe("a1");
  });

  it("answers a write that was in flight at the restart from the shadow, and sends it once", async () => {
    const fake = restartable();
    const runtime = createRustRuntime(fake.client as never, { CODEBOT_RUST_RUNTIME: "1" });
    if (!runtime) throw new Error("runtime expected");
    const port = rustBudget(runtime);
    await Effect.runPromise(port.updateBudget("t1", 700, 1000));
    fake.holdNextReserve();
    const answers: boolean[] = [];
    Effect.runFork(
      Effect.tap(port.reserve(reserve("a1", "t1")), ({ result }) => Effect.sync(() => answers.push(result))),
    );
    expect(port.heldThreads("a1")).toEqual(["t1"]);
    await Promise.resolve();
    await Promise.resolve();
    fake.die();
    await tick();
    fake.revive();
    await tick();
    expect(answers).toEqual([true]);
    expect(fake.calls.filter((call) => call === "runtime:contextBudget.reserve")).toHaveLength(1);
    expect(fake.held.size).toBe(0);
    expect(port.heldThreads("a1")).toEqual([]);
  });
});
