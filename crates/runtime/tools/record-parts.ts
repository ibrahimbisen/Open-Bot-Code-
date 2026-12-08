// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/parts.json: TurnSlots.mayStart, steerNoteFor, the agent-waits pure parts (prompt text, wake
// choice, tool results) and the UsageReadGate state machine. Run from the repo root:
//   bun crates/runtime/tools/record-parts.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import { Effect, Exit } from "effect";
import { AgentWaits, wokenWaitsPromptText } from "../../../src/backend/agent-waits/agent-waits";
import { AgentWaitLimitError } from "../../../src/backend/agent-waits/agent-wait-store";
import { steerNoteFor } from "../../../src/backend/agent/queue-controls";
import { TurnSlots } from "../../../src/backend/agent/turn-slots";
import { UsageReadGate } from "../../../src/backend/agent/usage-read-gate";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <T>(r: () => number, list: readonly T[]): T => list[Math.floor(r() * list.length)] as T;

// ---- TurnSlots ---------------------------------------------------------------------------------------------------
const slots: unknown[] = [];
const lanePool = ["a", "a:t1", "a:t2", "b", "b:t1", "c", "\u{1F600}x", "Ａy", "z"];
const dates = ["2026-01-01T00:00:00.000Z", "2026-01-01T00:00:01.000Z", "2026-01-02T00:00:00.000Z", "2025-12-31T23:59:59.999Z"];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed);
  const lanes = lanePool.filter(() => r() < 0.7);
  const limit = pick(r, [null, 1, 1, 2, 3, 4]);
  const running = new Set(lanes.filter(() => r() < 0.3));
  const waiting = new Set(lanePool.filter(() => r() < 0.6));
  const heads = new Map<string, { sender: { kind: string }; createdAt: string } | null>();
  for (const lane of lanePool)
    heads.set(
      lane,
      r() < 0.2 ? null : { sender: { kind: pick(r, ["user", "agent", "routine", "user"]) }, createdAt: pick(r, dates) },
    );
  const reads = { lanes: 0 };
  const ts = new TurnSlots({
    limit: () => limit,
    lanes: () => {
      reads.lanes += 1;
      return lanes;
    },
    isRunning: (lane) => running.has(lane),
    isWaiting: (lane) => waiting.has(lane),
    head: (lane) => (heads.get(lane) ?? null) as never,
  });
  const queries = [...lanePool].map((lane) => {
    const direct = ts.mayStart(lane);
    const inRound = ts.round(() => ts.mayStart(lane));
    if (direct !== inRound) throw new Error("round changes the answer");
    return { lane, result: direct };
  });
  slots.push({
    limit,
    lanes,
    running: [...running],
    waiting: [...waiting],
    heads: Object.fromEntries(
      [...heads].map(([lane, head]) => [lane, head === null ? null : { user: head.sender.kind === "user", createdAt: head.createdAt }]),
    ),
    queries,
  });
}

// ---- steerNoteFor ------------------------------------------------------------------------------------------------
const steer: unknown[] = [];
for (const provider of ["claude", "grok", "codex", "opencode", "gemini", "pi"] as const)
  for (const sender of [{ kind: "user" }, { kind: "agent", agentId: "x" }, { kind: "routine" }] as const)
    for (const text of ["hello", "/compact", "", "/"])
      steer.push({ provider, senderKind: sender.kind, text, result: steerNoteFor(provider as never, sender as never, text) });

// ---- agent waits ------------------------------------------------------------------------------------------------
const waitTexts = ["Do the thing", "multi\nline\ttext \"quoted\"", "emoji \u{1F600} and é", "", "<tag> & </tag>"];
function randomWait(r: () => number, i: number) {
  return {
    id: `w${i}`,
    agentId: "ag",
    note: pick(r, waitTexts),
    requestMessageId: `m${i}`,
    requestText: pick(r, waitTexts),
    routineId: pick(r, [null, "rt1"]),
    createdAt: pick(r, dates),
    wokenAt: pick(r, [null, dates[0]]),
    wakeDeliveryId: pick(r, [null, "dp", "dn"]),
  };
}
const promptTexts: unknown[] = [];
for (let seed = 1; seed <= 60; seed++) {
  const r = rng(5000 + seed);
  const waits = Array.from({ length: Math.floor(r() * 4) }, (_, i) => randomWait(r, i));
  promptTexts.push({ waits, result: wokenWaitsPromptText(waits as never) });
}

const wakes: unknown[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(9000 + seed);
  const waits = Array.from({ length: 1 + Math.floor(r() * 5) }, (_, i) => randomWait(r, i));
  const facts = waits.map((w) => ({
    id: w.id,
    // what the caller resolves from the mailbox and the task lanes
    wakePending: w.wakeDeliveryId === "dp",
    requestKnown: r() < 0.8,
    taskId: pick(r, [null, null, "t1", "t2"]),
    taskIsSide: r() < 0.5,
  }));
  const byWait = new Map(waits.map((w, i) => [w.id, facts[i]!]));
  const byRequest = new Map(waits.map((w) => [w.requestMessageId, byWait.get(w.id)!]));
  const named = pick(r, [null, null, "w0", "w1", "missing"]);
  const runTaskId = pick(r, [null, "t1", "t2"]);
  const marked: { ids: string[]; deliveryId: string }[] = [];
  const store = {
    get: (_agent: string, id: string) => waits.find((w) => w.id === id) ?? null,
    forRoutineRun: () => waits,
    markWoken: (_agent: string, ids: string[], deliveryId: string) => marked.push({ ids: [...ids], deliveryId }),
    list: () => waits,
  };
  const mailbox = {
    getDelivery: (id: string) => {
      if (id === "dp") return { delivery: { status: pick(() => 0.1, ["queued"]) } };
      if (id === "dn") return { delivery: { status: "completed" } };
      return byRequest.get(id)?.requestKnown ? { delivery: { status: "completed" } } : null;
    },
    taskIdForDelivery: (id: string) => byRequest.get(id)?.taskId ?? null,
  };
  const sideThreads = new Set(facts.filter((f) => f.taskIsSide).map((f) => f.taskId));
  const hooks = { emit: () => {}, isSideThread: (_a: string, task: string) => sideThreads.has(task) };
  const aw = new AgentWaits({ store: store as never, mailbox: mailbox as never, hooks: hooks as never });
  const result = aw.wakeForRun({ agentId: "ag", routineId: "rt1" }, "delivery1", named, runTaskId);
  // Per task id the side-thread flag is shared, so the fact list holds one flag per task.
  const taskIsSide = Object.fromEntries([...new Set(facts.map((f) => f.taskId).filter((t) => t !== null))].map((t) => [t as string, sideThreads.has(t)]));
  wakes.push({
    waitId: named,
    runTaskId,
    deliveryId: "delivery1",
    candidates: waits.map((w, i) => ({ id: w.id, wakePending: facts[i]!.wakePending, hasWakeDelivery: w.wakeDeliveryId !== null, requestKnown: facts[i]!.requestKnown, taskId: facts[i]!.taskId })),
    taskIsSide,
    namedFound: named !== null && waits.some((w) => w.id === named),
    result: { woken: marked.map((m) => m.ids).flat(), inRequestChats: [...result].map(([chat, ids]) => [chat, ids]) },
  });
}

// tool results
const toolResults: unknown[] = [];
const text = (response: any) => ({ success: response.success, text: response.contentItems[0].text });
for (let seed = 1; seed <= 50; seed++) {
  const r = rng(13000 + seed);
  const waits = Array.from({ length: Math.floor(r() * 5) }, (_, i) => randomWait(r, i));
  const opened = randomWait(r, 99);
  opened.routineId = pick(r, [null, "rt1"]);
  const openWaits = pick(r, [1, 5, 16, 17, 19, 20]);
  const failLimit = r() < 0.15;
  const store = {
    list: () => waits,
    count: () => openWaits,
    wokenBy: () => [],
    open: () => {
      if (failLimit) throw new AgentWaitLimitError("Too many open waits (20).");
      return opened;
    },
    delete: (_a: string, id: string) => id !== "gone",
  };
  const mailbox = {
    findDeliveriesByTurn: () => [{ delivery: { id: "d1", text: "ask", sender: { kind: "user" } } }],
  };
  const hooks = { emit: () => {}, ownsRoutine: () => true, hasRoutine: () => true, requireKnownAgent: () => {}, isSideThread: () => false };
  const aw = new AgentWaits({ store: store as never, mailbox: mailbox as never, hooks: hooks as never });
  const caller = { agentId: "ag", inExecutionThread: false };
  const call = (tool: string, args: unknown) => text(aw.handleTool({ tool, arguments: args, turnId: "turn" } as never, caller));
  toolResults.push({ kind: "await", wait: opened, openWaits, limit: INPUT_LIMITS.agentWaits, waits, limitError: failLimit ? "Too many open waits (20)." : null, result: call("await_event", { note: "n", routineId: opened.routineId ?? undefined }) });
  toolResults.push({ kind: "list", agentId: "ag", limit: INPUT_LIMITS.agentWaits, waits, result: call("list_waits", {}) });
  toolResults.push({ kind: "close", waitId: pick(r, ["w1", "gone"]), result: null as unknown });
  const last = toolResults[toolResults.length - 1] as any;
  last.result = call("close_wait", { waitId: last.waitId });
}

// ---- UsageReadGate ---------------------------------------------------------------------------------------------------
const gates: unknown[] = [];
const realNow = Date.now;
for (let seed = 1; seed <= 120; seed++) {
  const r = rng(21000 + seed);
  let now = 1_000_000;
  Date.now = () => now;
  const gate = new UsageReadGate();
  const ops: unknown[] = [];
  const steps = 8 + Math.floor(r() * 30);
  for (let i = 0; i < steps; i++) {
    now += pick(r, [0, 1000, 30_000, 4 * 60_000, 6 * 60_000, 70 * 60_000]);
    const kind = pick(r, ["run", "run", "run", "unlessWaiting", "unlessWaiting", "succeeded", "reset"]);
    if (kind === "run") {
      const outcome = pick(r, ["ok", "ok", "fail"]);
      const resetDuring = r() < 0.15;
      const staleAnswer = r() < 0.4;
      let staleAsked: number | null = null;
      const exit = Effect.runSyncExit(
        gate.run({
          read: Effect.suspend(() => {
            if (resetDuring) gate.reset();
            return outcome === "ok" ? Effect.succeed("read") : Effect.fail("boom");
          }),
          kept: () => "kept",
          stale: (readAt) => {
            staleAsked = readAt;
            return staleAnswer;
          },
        }),
      );
      const result = Exit.isSuccess(exit) ? (exit.value as string) : "fail";
      ops.push({ op: "run", now, outcome, resetDuring, staleAnswer, staleAsked, result });
    } else if (kind === "unlessWaiting") {
      const outcome = pick(r, ["ok", "ok", "fail"]);
      const resetDuring = r() < 0.15;
      const exit = Effect.runSyncExit(
        gate.unlessWaiting({
          read: Effect.suspend(() => {
            if (resetDuring) gate.reset();
            return outcome === "ok" ? Effect.succeed("read") : Effect.fail("boom");
          }),
          waiting: () => "waiting",
        }),
      );
      ops.push({ op: "unlessWaiting", now, outcome, resetDuring, result: Exit.isSuccess(exit) ? (exit.value as string) : "fail" });
    } else if (kind === "succeeded") {
      const startedAt = now - pick(r, [0, 500, 5000]);
      gate.succeeded(startedAt);
      ops.push({ op: "succeeded", now, startedAt });
    } else {
      gate.reset();
      ops.push({ op: "reset", now });
    }
  }
  gates.push({ ops });
}
Date.now = realNow;

writeFileSync(join(out, "parts.json"), `${JSON.stringify({ slots, steer, promptTexts, wakes, toolResults, gates })}\n`);
console.log("slots", slots.length, "steer", steer.length, "prompts", promptTexts.length, "wakes", wakes.length, "tools", toolResults.length, "gates", gates.length);
