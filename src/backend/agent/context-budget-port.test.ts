// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the store, the providers and the sidecar client.
import { readFileSync } from "node:fs";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { RustRuntime } from "../../main/rust-bridge/runtime";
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
});
