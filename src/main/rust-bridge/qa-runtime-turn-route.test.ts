// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the Rust runtime and the TS loop.
// QA-RT: independent tests of RustTurnRoute (src/backend/agent/rust-turn-route.ts), the TS side that sends turns to the
// Rust engine when CODEBOT_RUST_RUNTIME names `turns`. The Rust engine is a double that answers the way
// crates/runtime/src/host_ports/engines.rs does (its probe has `running`, `waiting` and `processes` sections, built by
// `turn_probe`). Each `it.fails` is a QA bug of docs/rust-migration/status/qa-runtime.md: it states the right behavior
// (the behavior with the flag off) and fails today.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { AgentClient } from "../../backend/agent-client";
import { RustTurnRoute } from "../../backend/agent/rust-turn-route";
import type { EngineReply, HostScopeHandler, TurnProbe, TurnsChanged } from "./runtime";

type Reply = EngineReply & { probe?: TurnProbe | null };
type Notification = { method: string; params: Record<string, unknown> };

function client(provider = "claude"): AgentClient {
  return { provider, request: () => "answered", on: () => undefined } as unknown as AgentClient;
}

/** The Rust engine double: records requests; `answer` builds each reply from the notification. */
function fakeRust(answer: (notification: Notification, clientId: string) => Reply) {
  const requests: { method: string; params: Record<string, unknown> }[] = [];
  const ok: Reply = { status: "ok", result: null };
  const turns = new Proxy(
    {},
    {
      get: (_t, key: string) => {
        if (key === "handleNotification")
          return async (params: Record<string, unknown>) => {
            requests.push({ method: key, params });
            const source = params.source as { id: string };
            return answer(params.notification as Notification, source.id);
          };
        return async (...args: unknown[]) => {
          requests.push({ method: key, params: { args } });
          return ok;
        };
      },
    },
  );
  const rust = {
    turns,
    servingHostCalls: 0,
    uses: () => false,
    serveHost: (_scope: string, _handler: HostScopeHandler) => () => undefined,
    onTurnsChanged: (_listener: (payload: TurnsChanged) => void) => () => undefined,
    onConnection: (_listener: (event: "lost" | "restarted") => void) => () => undefined,
  };
  return { rust: rust as never, requests };
}

/** The TypeScript loop double: records the events it runs; `values` are its read answers. */
function fakeTs(values: Record<string, unknown> = {}) {
  const calls: { method: string; args: unknown[] }[] = [];
  const answers: Record<string, unknown> = {
    failedTurns: new Map(),
    turnStartedAt: null,
    earliestRunningTurnStartedAt: null,
    lastEventAt: null,
    hasEnded: false,
    isCompleting: false,
    backgroundWork: [],
    backgroundProcesses: [],
    ...values,
  };
  const effects = new Set(["handleNotification", "interruptTurnsOf", "settleOrphanedTurn", "dispose"]);
  const ts = new Proxy(
    { fileHistory: {} },
    {
      get: (target, key: string) => {
        if (key in target) return (target as Record<string, unknown>)[key];
        if (key === "then") return undefined;
        return (...args: unknown[]) => {
          calls.push({ method: key, args });
          if (effects.has(key)) return Effect.void;
          const value = answers[key];
          return typeof value === "function" ? (value as (...a: unknown[]) => unknown)(...args) : value;
        };
      },
    },
  );
  return { ts: ts as never, calls, answers };
}

function deps() {
  return {
    conversation: {
      agentForThread: (threadId: string) => (threadId === "thr-a" ? "a" : undefined),
      publicThreadId: (_agentId: string, threadId: string) => threadId,
      channelForThread: () => undefined,
      ensureSnapshot: () => ({ agentId: "a", threadId: "thr-a", revision: 0, messages: [] }),
      isTaskThread: () => false,
      isRoutineSession: () => false,
    },
    hooks: { inMessagingLane: () => false, taskForThread: () => null, emitError: () => undefined },
    store: { database: { usage: {} }, get: (agentId: string) => ({ id: agentId, threadId: "thr-a" }) },
    mailbox: { findDeliveriesByTurn: () => [] },
  } as never;
}

/**
 * Plays the Rust loop's state for one thread (thr-a, agent a) the way `turn_lifecycle` keeps it: running turns,
 * `waiting_threads` from `codebot/background-work`, and background processes from `codebot/background-process`.
 */
function engineModel() {
  const running: Record<string, { agentId: string; threadId: string; clientId: string; startedAt: number }> = {};
  const waiting: Record<string, { agentId: string; clientId: string; since: number }> = {};
  const processes = new Map<string, Record<string, unknown>>();
  return (notification: Notification, clientId: string): Reply => {
    const p = notification.params;
    const turnId = (p.turn as { id?: string } | undefined)?.id ?? (p.turnId as string | undefined);
    if (notification.method === "turn/started" && turnId) running[turnId] = { agentId: "a", threadId: "thr-a", clientId, startedAt: 100 };
    if (notification.method === "turn/completed" && turnId) delete running[turnId];
    if (notification.method === "codebot/background-work") {
      if (p.running === true) waiting[p.threadId as string] = { agentId: "a", clientId, since: 100 };
      else delete waiting[p.threadId as string];
    }
    if (notification.method === "codebot/background-process") {
      const process = { ...(p.process as Record<string, unknown>), agentId: "a" };
      processes.set(process.id as string, process);
    }
    return {
      status: "ok",
      result: null,
      probe: { running: { ...running }, waiting: { ...waiting }, processes: [...processes.values()] } as TurnProbe,
    };
  };
}

async function route(tsValues: Record<string, unknown> = {}) {
  const r = fakeRust(engineModel());
  const t = fakeTs(tsValues);
  const turns = new RustTurnRoute({ rust: r.rust, ts: t.ts, deps: deps(), home: "/home/u" });
  await turns.ready;
  return { ...r, ...t, turns };
}

const N = (method: string, params: Record<string, unknown>): Notification => ({ method, params });
const run = (turns: RustTurnRoute, notification: Notification, source: AgentClient) =>
  Effect.runPromise(turns.handleNotification(notification as never, source));
const engineMethods = (requests: { method: string; params: Record<string, unknown> }[]) =>
  requests.filter((r) => r.method === "handleNotification").map((r) => (r.params.notification as Notification).method);

/**
 * A route whose engine request for `turn/completed` ends the way the core RustBridgeClient ends a request after its
 * default 30 s (`RustBridgeTimeoutError`), while the engine on the sidecar is still inside the event, waiting for a
 * slow port (the Rust host-call limit is 120 s, `DEFAULT_HOST_TIMEOUT`; `images.waitForOperations` waits for image
 * generations with no limit). `hostCall` plays a port call the engine makes after that.
 */
async function timedOutRoute() {
  const requests: string[] = [];
  let serve: HostScopeHandler | null = null;
  const marked: unknown[][] = [];
  const turns = new Proxy(
    {},
    {
      get: (_t, key: string) => async (params: Record<string, unknown>) => {
        if (key !== "handleNotification") return { status: "ok", result: null };
        const notification = params.notification as Notification;
        requests.push(notification.method);
        if (notification.method === "turn/completed")
          throw Object.assign(new Error("runtime:turns.handleNotification took longer than 30000 ms."), { name: "RustBridgeTimeoutError" });
        const source = params.source as { id: string };
        return { status: "ok", result: null, probe: { running: { t1: { agentId: "a", threadId: "thr-a", clientId: source.id, startedAt: 100 } } } };
      },
    },
  );
  const rust = {
    turns,
    servingHostCalls: 0,
    uses: () => false,
    serveHost: (_scope: string, handler: HostScopeHandler) => {
      serve = handler;
      return () => {
        serve = null;
      };
    },
    onTurnsChanged: () => () => undefined,
    onConnection: () => () => undefined,
  };
  const t = fakeTs();
  const d = deps() as unknown as Record<string, Record<string, unknown>>;
  (d.mailbox as Record<string, unknown>).markTerminal = (...args: unknown[]) => {
    marked.push(args);
    return Effect.void;
  };
  const route = new RustTurnRoute({ rust: rust as never, ts: t.ts, deps: d as never, home: "/home/u" });
  await route.ready;
  const hostCall = (name: string, args: unknown[]) => {
    if (!serve) throw new Error("the route stopped serving port calls");
    return serve({ id: 7, scope: "turns", ctx: "n2", name, args });
  };
  return { route, requests, calls: t.calls, marked, hostCall };
}

describe("QA-RT RustTurnRoute: an engine request that times out", () => {
  // QA bug #5: after a timed-out engine request the route reruns the event on the TypeScript loop, but it keeps
  // answering the port calls of the engine, which is still running the same event. Both loops then complete the turn
  // (two `mailbox.markTerminal`, two drains, two `conversationTurnEnded`...).
  it.fails("QA bug #5: once the route gave the event to the TypeScript loop, late port calls of the engine do no writes", async () => {
    const { route, requests, calls, marked, hostCall } = await timedOutRoute();
    const source = client();
    await run(route, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(route, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    expect(requests).toEqual(["turn/started", "turn/completed"]);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(1);
    await expect(hostCall("mailbox.markTerminal", ["a", ["d1"], "completed", null])).rejects.toThrow();
    expect(marked).toEqual([]);
  });

  it("QA bug #5 (as it is today): the TypeScript loop reruns turn/completed and the engine's late markTerminal still runs", async () => {
    const { route, calls, marked, hostCall } = await timedOutRoute();
    const source = client();
    await run(route, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(route, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    const rerun = calls.filter((c) => c.method === "handleNotification").map((c) => (c.args[0] as Notification).method);
    expect(rerun).toEqual(["turn/completed"]);
    // The TypeScript loop got no `adoptTurn`: it completes a turn it never saw start.
    expect(calls.some((c) => c.method === "adoptTurn")).toBe(false);
    await hostCall("mailbox.markTerminal", ["a", ["d1"], "completed", null]);
    expect(marked).toEqual([["a", ["d1"], "completed", null]]);
  });
});

describe("QA-RT RustTurnRoute: events after a Rust turn ended", () => {
  // QA bug #1: background work that a Rust-owned turn started never ends in the route's view.
  // `#owner` routes an event without a turn id to Rust only while a Rust turn runs on its thread. The closing
  // `codebot/background-work` event (acp-client.ts sends `{threadId, running}`, no turn id) comes after the turn ended,
  // so it goes to the TypeScript loop, which never saw the work start; the engine keeps the thread in
  // `waiting_threads`, and `backgroundWork()` reports it for the rest of the session.
  it.fails("QA bug #1: the end of background work reaches the loop that saw it start", async () => {
    const { turns, requests } = await route();
    const source = client();
    await run(turns, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: true }), source);
    await run(turns, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    expect(turns.backgroundWork(new Set(["a"]))).toHaveLength(1);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: false, closed: true }), source);
    expect(engineMethods(requests)).toContain("codebot/background-work");
    expect(engineMethods(requests).filter((m) => m === "codebot/background-work")).toHaveLength(2);
    expect(turns.backgroundWork(new Set(["a"]))).toEqual([]);
  });

  it("QA bug #1 (as it is today): the closing event goes to the TypeScript loop and the work stays listed", async () => {
    const { turns, requests, calls } = await route();
    const source = client();
    await run(turns, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: true }), source);
    await run(turns, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: false, closed: true }), source);
    expect(engineMethods(requests)).toEqual(["turn/started", "codebot/background-work", "turn/completed"]);
    expect(calls.filter((c) => c.method === "handleNotification").map((c) => (c.args[0] as Notification).method)).toEqual([
      "codebot/background-work",
    ]);
    expect(turns.backgroundWork(new Set(["a"]))).toEqual([{ agentId: "a", taskId: null, since: 100 }]);
  });

  // QA bug #2: the same routing hole for background processes, made worse by the merge in `backgroundProcesses`, where
  // the engine's entry replaces the TypeScript loop's entry of the same id. The process exits after the turn ended: the
  // exit event goes to the TypeScript loop, which records `exited`, but the route keeps answering `running`.
  it.fails("QA bug #2: a background process that exits after its Rust turn ended is not shown as running", async () => {
    const exited = { id: "p1", agentId: "a", threadId: "thr-a", command: "npm run dev", status: "exited", startedAt: "2026-12-09T10:00:00.000Z" };
    const { turns } = await route({ backgroundProcesses: [exited] });
    const source = client();
    const process = (status: string) => ({ id: "p1", threadId: "thr-a", command: "npm run dev", status, startedAt: "2026-12-09T10:00:00.000Z" });
    await run(turns, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(turns, N("codebot/background-process", { threadId: "thr-a", process: process("running") }), source);
    await run(turns, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    await run(turns, N("codebot/background-process", { threadId: "thr-a", process: process("exited") }), source);
    const shown = turns.backgroundProcesses(new Set(["a"])) as unknown as Array<{ id: string; status: string }>;
    expect(shown.find((p) => p.id === "p1")?.status).toBe("exited");
  });

  it("QA bug #2 (as it is today): the engine's stale `running` entry hides the TypeScript loop's `exited` one", async () => {
    const exited = { id: "p1", agentId: "a", threadId: "thr-a", command: "npm run dev", status: "exited", startedAt: "2026-12-09T10:00:00.000Z" };
    const { turns, requests } = await route({ backgroundProcesses: [exited] });
    const source = client();
    const process = (status: string) => ({ id: "p1", threadId: "thr-a", command: "npm run dev", status, startedAt: "2026-12-09T10:00:00.000Z" });
    await run(turns, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(turns, N("codebot/background-process", { threadId: "thr-a", process: process("running") }), source);
    await run(turns, N("turn/completed", { threadId: "thr-a", turn: { id: "t1", status: "completed" } }), source);
    await run(turns, N("codebot/background-process", { threadId: "thr-a", process: process("exited") }), source);
    expect(engineMethods(requests)).toEqual(["turn/started", "codebot/background-process", "turn/completed"]);
    const shown = turns.backgroundProcesses(new Set(["a"])) as unknown as Array<{ id: string; status: string }>;
    expect(shown).toHaveLength(1);
    expect(shown[0]?.status).toBe("running");
  });

  it("an event of a running Rust turn without a turn id goes to the engine", async () => {
    const { turns, requests } = await route();
    const source = client();
    await run(turns, N("turn/started", { threadId: "thr-a", turn: { id: "t1" } }), source);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: true }), source);
    await run(turns, N("codebot/background-work", { threadId: "thr-a", running: false }), source);
    expect(engineMethods(requests)).toEqual(["turn/started", "codebot/background-work", "codebot/background-work"]);
    expect(turns.backgroundWork(new Set(["a"]))).toEqual([]);
  });

  it("events of a thread no agent owns stay on the TypeScript loop", async () => {
    const { turns, requests, calls } = await route();
    await run(turns, N("turn/started", { threadId: "thr-unknown", turn: { id: "t1" } }), client());
    expect(engineMethods(requests)).toEqual([]);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(1);
  });
});
