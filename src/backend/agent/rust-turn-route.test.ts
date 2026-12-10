// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the Rust runtime and the TS loop.
// biome-ignore-all lint/plugin: the test doubles answer engine requests by method name with plain records.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ConversationMessage, ConversationSnapshot } from "@codebot/contracts/ipc";
import { Effect, Exit } from "effect";
import { describe, expect, it } from "vitest";
import type { EngineReply, HostCall, HostScopeHandler, TurnProbe, TurnsChanged } from "../../main/rust-bridge/runtime";
import type { AgentClient } from "../agent-client";
import { CodeBotDatabase } from "../codebot-database";
import { ConversationReader } from "./conversation-reader";
import { ConversationRuntime } from "./conversation-runtime";
import { RustTurnRoute, turnIdOf, typeScriptTurnLoop } from "./rust-turn-route";

type Reply = EngineReply & { probe?: TurnProbe | null };

function client(provider = "codex"): AgentClient {
  return { provider, request: () => "answered", on: () => undefined } as unknown as AgentClient;
}

function fakeRust(options: { initFails?: boolean; parts?: string[] } = {}) {
  const requests: { method: string; params: unknown }[] = [];
  let serve: HostScopeHandler | null = null;
  let connection: ((event: "lost" | "restarted") => void) | null = null;
  let changed: ((payload: TurnsChanged) => void) | null = null;
  const replies: Record<string, (params: Record<string, unknown>) => Reply | Promise<Reply>> = {};
  const ok = (result: unknown = null): Reply => ({ status: "ok", result });
  const answer = (method: string) => async (params: Record<string, unknown>) => {
    requests.push({ method, params });
    return (await replies[method]?.(params)) ?? ok();
  };
  const turns = new Proxy(
    {},
    {
      get: (_target, key: string) => {
        if (key === "init")
          return async (params: Record<string, unknown>) => {
            requests.push({ method: "init", params });
            if (options.initFails) throw new Error("sidecar gone");
            return ok();
          };
        if (key === "deliveriesStarting")
          return (deliveryIds: string[], pickedAt: number) => answer(key)({ deliveryIds, pickedAt });
        if (key === "dropTurn") return (turnId: string, markEnded: boolean) => answer(key)({ turnId, markEnded });
        if (key === "interruptTurnsOf")
          return (ctx: string, clientId: string, keepRecoverable: boolean) =>
            answer(key)({ ctx, clientId, keepRecoverable });
        if (
          key === "handleNotification" ||
          key === "handleStreamingDelta" ||
          key === "settleOrphanedTurn" ||
          key === "requestNoUpdate" ||
          key === "reportRoutineFailure"
        )
          return (params: Record<string, unknown>) => answer(key)(params);
        if (key === "finishCheckDone")
          return (ctx: string, turnId: string, result: unknown) => answer(key)({ ctx, turnId, result });
        return (...args: unknown[]) => answer(key)({ args });
      },
    },
  );
  const rust = {
    turns,
    servingHostCalls: 0,
    uses: (part: string) => options.parts?.includes(part) === true,
    serveHost(scope: string, handler: HostScopeHandler) {
      expect(scope).toBe("turns");
      serve = handler;
      return () => {
        serve = null;
      };
    },
    onTurnsChanged(listener: (payload: TurnsChanged) => void) {
      changed = listener;
      return () => undefined;
    },
    onConnection(listener: (event: "lost" | "restarted") => void) {
      connection = listener;
      return () => undefined;
    },
  };
  return {
    rust: rust as never,
    requests,
    replies,
    hostCall: (call: Omit<HostCall, "id" | "scope">) => {
      if (!serve) throw new Error("not serving");
      return serve({ id: 1, scope: "turns", ...call });
    },
    lose: () => connection?.("lost"),
    emitChanged: (payload: TurnsChanged) => changed?.(payload),
  };
}

function fakeTs() {
  const calls: { method: string; args: unknown[] }[] = [];
  const values: Record<string, unknown> = {
    failedTurns: new Map([["ts-agent", "ts-turn"]]),
    turnStartedAt: null,
    earliestRunningTurnStartedAt: 500,
    lastEventAt: 10,
    hasEnded: false,
    isCompleting: false,
    takeTurnTiming: null,
    backgroundWork: [],
    subagentTurns: [],
    backgroundProcesses: [],
    workingCodexChildren: [],
    requestNoUpdate: "quiet",
    quietChannelTurn: false,
  };
  const effects = new Set(["handleNotification", "interruptTurnsOf", "settleOrphanedTurn", "dispose"]);
  const gate: { held: (() => void)[] | null } = { held: null };
  const ts = new Proxy(
    { fileHistory: { kind: "history" } },
    {
      get: (target, key: string) => {
        if (key in target) return (target as Record<string, unknown>)[key];
        if (key === "then") return undefined;
        if (key === "afterEarlierEvents")
          return (run: () => void) => {
            calls.push({ method: key, args: [] });
            if (gate.held) gate.held.push(run);
            else run();
          };
        return (...args: unknown[]) => {
          calls.push({ method: key, args });
          if (effects.has(key)) return Effect.void;
          return values[key];
        };
      },
    },
  );
  return { ts: ts as never, calls, values, gate };
}

function deps(
  options: {
    channelThreads?: string[];
    compactionThreads?: string[];
    checkFinish?: (agentId: string, input: unknown) => unknown;
  } = {},
) {
  const usageCalls: unknown[][] = [];
  const agentThreads = new Map([
    ["thr-a", "a"],
    ["thr-b", "b"],
  ]);
  return {
    usageCalls,
    deps: {
      conversation: {
        agentForThread: (threadId: string) => agentThreads.get(threadId),
        publicThreadId: (_agentId: string, threadId: string) => threadId,
        channelForThread: (threadId: string) => (options.channelThreads?.includes(threadId) ? { id: "ch" } : undefined),
        ensureSnapshot: () => ({ agentId: "a", threadId: "thr-a", revision: 0, messages: [] }),
        isTaskThread: () => false,
        isRoutineSession: () => false,
        publishConversation: (...args: unknown[]) => usageCalls.push(["publishConversation", ...args]),
      },
      hooks: {
        inMessagingLane: () => false,
        checkFinish: options.checkFinish ?? (() => Effect.succeed(null)),
        emitError: (...args: unknown[]) => usageCalls.push(["emitError", ...args]),
        taskForThread: () => null,
      },
      store: {
        database: { usage: {} },
        get: (agentId: string) => ({ id: agentId, threadId: `thr-${agentId}` }),
      },
      mailbox: { findDeliveriesByTurn: () => [] },
      compaction: { requested: (threadId: string) => options.compactionThreads?.includes(threadId) === true },
    } as never,
  };
}

const started = (threadId: string, turnId: string) => ({
  method: "turn/started",
  params: { threadId, turn: { id: turnId } },
});
const completed = (threadId: string, turnId: string) => ({
  method: "turn/completed",
  params: { threadId, turn: { id: turnId } },
});
const running = (turnId: string, clientId: string, startedAt = 100): TurnProbe => ({
  running: { [turnId]: { agentId: "a", threadId: "thr-a", clientId, startedAt } },
});

async function route(
  options: {
    initFails?: boolean;
    channelThreads?: string[];
    compactionThreads?: string[];
    parts?: string[];
    checkFinish?: (agentId: string, input: unknown) => unknown;
  } = {},
) {
  const r = fakeRust(options);
  const t = fakeTs();
  const d = deps(options);
  const turns = new RustTurnRoute({ rust: r.rust, ts: t.ts, deps: d.deps, home: "/home/u" });
  await turns.ready;
  return { ...r, ...t, ...d, turns };
}

describe("turnIdOf", () => {
  it("reads turnId or turn.id", () => {
    expect(turnIdOf({ turnId: "t" })).toBe("t");
    expect(turnIdOf({ turn: { id: "u" } })).toBe("u");
    expect(turnIdOf({ turn: { id: "" } })).toBeNull();
    expect(turnIdOf(null)).toBeNull();
  });
});

describe("RustTurnRoute", () => {
  it("starts the engine with the loop options", async () => {
    const { requests } = await route();
    expect(requests[0]).toEqual({
      method: "init",
      params: { home: "/home/u", hasCheckFinish: true, hasStepDetail: false },
    });
  });

  it("sends the events of a turn it owns to Rust and answers reads from the probe", async () => {
    const { turns, requests, replies, calls } = await route();
    const source = client();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id, 1234),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    expect(turns.turnStartedAt("t1")).toBe(1234);
    expect(turns.earliestRunningTurnStartedAt()).toBe(500);
    replies.handleNotification = () => ({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    expect(turns.hasEnded("t1")).toBe(true);
    const sent = requests.filter((r) => r.method === "handleNotification");
    expect(sent.map((r) => (r.params as { notification: { method: string } }).notification.method)).toEqual([
      "turn/started",
      "turn/completed",
    ]);
    expect((sent[0]?.params as { source?: { provider?: string } } | undefined)?.source?.provider).toBe("codex");
    expect(calls.filter((c) => c.method === "handleNotification")).toEqual([]);
  });

  it("hands an unsupported event, and the rest of its turn, to the TypeScript loop", async () => {
    const { turns, requests, replies, calls } = await route();
    const source = client();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    replies.handleNotification = () => ({ status: "unsupported", reason: "plan or subagent update" });
    const plan = { method: "turn/plan/updated", params: { threadId: "thr-a", turnId: "t1" } };
    await Effect.runPromise(turns.handleNotification(plan, source));
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    expect(
      calls.filter((c) => c.method === "handleNotification").map((c) => (c.args[0] as { method: string }).method),
    ).toEqual(["turn/plan/updated", "turn/completed"]);
    expect(requests.filter((r) => r.method === "handleNotification")).toHaveLength(2);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.find((r) => r.method === "dropTurn")?.params).toEqual({ turnId: "t1", markEnded: false });
    expect(turns.handedOver().get("plan or subagent update")).toBe(1);
    expect(turns.turnStartedAt("t1")).toBeNull();
  });

  it("gives the TypeScript loop the state of a handed-over turn from before the event", async () => {
    const { turns, replies, calls, requests } = await route();
    const source = client();
    const state = (id: string, produced: boolean) => ({
      turnId: "t1",
      running: { client: { $client: id, provider: "codex" }, agentId: "a", threadId: "thr-a", produced },
      marks: ["quietTurns"],
      values: { turnRetries: 1 },
      items: ["i1"],
    });
    replies.handleNotification = (params) => {
      const id = (params.source as { id: string }).id;
      return {
        status: "ok",
        result: null,
        probe: { ...running("t1", id), states: { t1: state(id, false) } } as TurnProbe,
      };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    replies.handleNotification = (params) => ({
      status: "unsupported",
      reason: "plan or finish-check continuation",
      probe: { states: { t1: state((params.source as { id: string }).id, true) } } as TurnProbe,
    });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    const adopt = calls.find((c) => c.method === "adoptTurn");
    expect(adopt?.args[1]).toBe(source);
    expect((adopt?.args[0] as { running?: { produced?: boolean } } | undefined)?.running?.produced).toBe(false);
    expect(calls.map((c) => c.method).indexOf("adoptTurn")).toBeLessThan(
      calls.map((c) => c.method).indexOf("handleNotification"),
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.find((r) => r.method === "dropTurn")?.params).toEqual({ turnId: "t1", markEnded: false });
    expect(turns.turnStartedAt("t1")).toBeNull();
  });

  it("keeps channel turns, child threads and turns it never saw start on the TypeScript loop", async () => {
    const { turns, requests, calls } = await route({ channelThreads: ["thr-b"] });
    const source = client();
    await Effect.runPromise(turns.handleNotification(started("thr-b", "t2"), source));
    await Effect.runPromise(turns.handleNotification(started("child-thread", "t3"), source));
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t-old"), source));
    expect(requests.filter((r) => r.method === "handleNotification")).toEqual([]);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(3);
  });

  it("runs events in arrival order across both loops", async () => {
    const { turns, replies } = await route();
    const order: string[] = [];
    const source = client();
    let release: () => void = () => undefined;
    replies.handleNotification = (params) =>
      new Promise((resolve) => {
        release = () => {
          order.push("rust started");
          resolve({ status: "ok", result: null, probe: running("t1", (params.source as { id: string }).id) });
        };
      });
    const first = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    const second = Effect.runPromise(turns.handleNotification(completed("thr-b", "other"), source)).then(() =>
      order.push("ts other"),
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(order).toEqual([]);
    release();
    await Promise.all([first, second]);
    expect(order).toEqual(["rust started", "ts other"]);
  });

  it("answers the engine's port calls with the sending client", async () => {
    const { turns, replies, hostCall } = await route();
    const source = client("claude");
    let answer: unknown;
    replies.handleNotification = async (params) => {
      answer = await hostCall({ ctx: params.ctx as string, name: "client.request", args: [] });
      return { status: "ok", result: null };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    expect(answer).toBe("answered");
  });

  it("publishes a snapshot without a signature when the engine sends null for it", async () => {
    const { turns, replies, hostCall, usageCalls } = await route();
    const snapshot = { agentId: "a", threadId: "thr-a", revision: 0, messages: [] };
    replies.handleNotification = async (params) => {
      const ctx = params.ctx as string;
      await hostCall({ ctx, name: "conversation.publishConversation", args: [snapshot, null] });
      await hostCall({ ctx, name: "conversation.publishConversation", args: [snapshot, "sig"] });
      return { status: "ok", result: null };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    const published = usageCalls.filter((entry) => entry[0] === "publishConversation");
    expect(published.map((entry) => entry[2])).toEqual([undefined, "sig"]);
    expect(published.map((entry) => entry.length)).toEqual([3, 3]);
  });

  it("gives the app ports the sets, callbacks, errors and live messages that the TypeScript loop gives", async () => {
    const r = fakeRust();
    const made = deps();
    const base = made.deps as unknown as Record<string, Record<string, unknown>>;
    const seen: Record<string, unknown[]> = {};
    const spy =
      (name: string, answer: unknown = true) =>
      (...args: unknown[]) => {
        seen[name] = args;
        return answer;
      };
    const live = {
      agentId: "a",
      threadId: "thr-a",
      revision: 3,
      messages: [{ id: "m1", turnId: "t1", text: "Done: see report.pdf" }],
    };
    const routeDeps = {
      ...base,
      conversation: { ...base.conversation, ensureSnapshot: () => live },
      mailbox: {
        ...base.mailbox,
        awaitsTeammate: spy("awaitsTeammate"),
        heldByTask: spy("heldByTask"),
        hasAgentMessageFromTurnTo: spy("hasAgentMessageFromTurnTo"),
        hasAgentReplyOrRequestFromTurnTo: spy("hasAgentReplyOrRequestFromTurnTo"),
        answerFailedRequest: spy("answerFailedRequest", Effect.succeed(null)),
      },
      hooks: {
        ...base.hooks,
        taskOpen: (taskId: string) => taskId === "task-open",
        attachAnswerFiles: (_agentId: string, snapshot: unknown, answer: { attachments?: unknown[] }) => {
          answer.attachments = [{ name: "report.pdf" }];
          seen.attachAnswerFiles = [snapshot, answer];
          return Effect.void;
        },
      },
      store: { ...base.store, has: (id: string) => id === "known" },
      providers: { completeCodexLogin: spy("completeCodexLogin", Effect.void) },
      instructions: { finishTurn: spy("finishTurn", Effect.succeed(null)) },
    };
    const turns = new RustTurnRoute({ rust: r.rust, ts: fakeTs().ts, deps: routeDeps as never, home: "/home/u" });
    await turns.ready;
    const port = (name: string, args: unknown[]) => r.hostCall({ ctx: null, name, args });

    await port("mailbox.awaitsTeammate", ["a", null, ["t1", "t2"]]);
    expect(seen.awaitsTeammate).toEqual(["a", null, new Set(["t1", "t2"])]);
    await port("mailbox.awaitsTeammate", ["a", null, null]);
    expect(seen.awaitsTeammate).toEqual(["a", null, null]);
    await port("mailbox.heldByTask", ["a", "req", ["task-1"]]);
    expect(seen.heldByTask).toEqual(["a", "req", new Set(["task-1"])]);
    await port("mailbox.heldByTask", ["a", "req"]);
    expect(seen.heldByTask).toEqual(["a", "req"]);
    await port("mailbox.hasAgentMessageFromTurnTo", ["a", "t1", "b", []]);
    expect(seen.hasAgentMessageFromTurnTo?.[3]).toEqual(new Set());
    await port("mailbox.hasAgentReplyOrRequestFromTurnTo", ["a", "t1", "b", ["r1"]]);
    expect(seen.hasAgentReplyOrRequestFromTurnTo?.[3]).toEqual(new Set(["r1"]));

    await port("mailbox.answerFailedRequest", ["d1", null, null, false, true]);
    const [deliveryId, taskOpen, agentExists, recovered, temporary] = seen.answerFailedRequest ?? [];
    expect([deliveryId, recovered, temporary]).toEqual(["d1", false, true]);
    expect((taskOpen as (taskId: string) => boolean)("task-open")).toBe(true);
    expect((taskOpen as (taskId: string) => boolean)("task-done")).toBe(false);
    expect((agentExists as (id: string) => boolean)("known")).toBe(true);
    expect((agentExists as (id: string) => boolean)("gone")).toBe(false);

    await port("providers.completeCodexLogin", [{ success: true }, null, null]);
    expect(typeof seen.completeCodexLogin?.[2]).toBe("function");

    await port("instructions.finishTurn", ["a", "t1", null]);
    expect(seen.finishTurn).toEqual(["a", "t1", undefined]);
    await port("hooks.emitError", ["agent_error", null, null, null, null]);
    await port("hooks.emitError", ["agent_error", "Blocked.", "a", { causeCode: "content_blocked" }, null]);
    expect(made.usageCalls).toEqual([
      ["emitError", "agent_error", undefined, undefined, undefined, undefined],
      ["emitError", "agent_error", "Blocked.", "a", { causeCode: "content_blocked" }, undefined],
    ]);

    const answer = { id: "m1", turnId: "t1", text: "Done: see report.pdf" };
    await port("hooks.attachAnswerFiles", ["a", { ...live, messages: [{ ...answer }] }, answer, ["/w/report.pdf"]]);
    expect(seen.attachAnswerFiles?.[0]).toBe(live);
    expect(seen.attachAnswerFiles?.[1]).toBe(live.messages[0]);
    expect(live.messages[0]).toMatchObject({ id: "m1", attachments: [{ name: "report.pdf" }] });
    expect(answer).not.toHaveProperty("attachments");
  });

  it("answers the sync ports with the changed live snapshot, so the engine keeps the change", async () => {
    const r = fakeRust();
    const base = deps().deps as unknown as Record<string, Record<string, unknown>>;
    const live = {
      agentId: "a",
      threadId: "thr-a",
      revision: 3,
      messages: [{ id: "d1", author: "user", text: "Hi", delivery: { id: "d1", status: "starting", position: 0 } }],
    };
    const synced: string[] = [];
    const routeDeps = {
      ...base,
      conversation: { ...base.conversation, ensureSnapshot: () => live },
      mailboxSync: {
        syncDeliveryMessage: (snapshot: typeof live, deliveryId: string) => {
          synced.push(`delivery:${deliveryId}`);
          const message = snapshot.messages.find((candidate) => candidate.id === deliveryId);
          if (message)
            Object.assign(message, { turnId: "t1", delivery: { id: deliveryId, status: "running", position: 0 } });
        },
        syncMailboxMessages: (snapshot: typeof live, mailboxMessages?: unknown) => {
          synced.push(`mailbox:${mailboxMessages === undefined}`);
          snapshot.messages.push({
            id: "m2",
            author: "user",
            text: "From the mailbox",
            delivery: { id: "m2", status: "running", position: 1 },
          });
        },
      },
    };
    const turns = new RustTurnRoute({ rust: r.rust, ts: fakeTs().ts, deps: routeDeps as never, home: "/home/u" });
    await turns.ready;
    const engineCopy = JSON.parse(JSON.stringify(live)) as typeof live;

    const afterDelivery = await r.hostCall({
      ctx: null,
      name: "mailboxSync.syncDeliveryMessage",
      args: [engineCopy, "d1"],
    });
    expect(afterDelivery).toMatchObject({
      revision: 3,
      messages: [{ id: "d1", turnId: "t1", delivery: { status: "running" } }],
    });
    const afterMailbox = await r.hostCall({
      ctx: null,
      name: "mailboxSync.syncMailboxMessages",
      args: [afterDelivery],
    });
    expect((afterMailbox as typeof live).messages.map((message) => message.id)).toEqual(["d1", "m2"]);
    expect(synced).toEqual(["delivery:d1", "mailbox:true"]);
    expect(live.messages).toHaveLength(2);
  });

  it("keeps the app's snapshot changes that the engine copy does not have, and emits the live snapshot", async () => {
    const r = fakeRust();
    const base = deps().deps as unknown as Record<string, Record<string, unknown>>;
    const live = {
      agentId: "a",
      threadId: "thr-a",
      activeTurnId: "t1" as string | null,
      revision: 3,
      messages: [{ id: "d1", author: "user", turnId: "t1", delivery: { id: "d1", status: "running" } }] as Array<
        Record<string, unknown>
      >,
    };
    const emitted: unknown[][] = [];
    const routeDeps = {
      ...base,
      conversation: {
        ...base.conversation,
        ensureSnapshot: () => live,
        emitConversation: (snapshot: unknown, eventType?: string, detail?: unknown) => {
          emitted.push([snapshot === live, eventType, detail, structuredClone(live.messages.map((m) => m.id))]);
          live.revision += 1;
        },
      },
      mailboxSync: {
        emitQueue: () => {
          live.messages.push({ id: "d2", author: "user", delivery: { id: "d2", status: "queued" } });
          Object.assign(live.messages[0] as object, { delivery: { id: "d1", status: "completed" } });
        },
      },
    };
    const turns = new RustTurnRoute({ rust: r.rust, ts: fakeTs().ts, deps: routeDeps as never, home: "/home/u" });
    await turns.ready;
    const port = async (name: string, args: unknown[]) =>
      JSON.parse(JSON.stringify((await r.hostCall({ ctx: null, name, args })) ?? null)) as unknown;

    const copy = (await port("conversation.ensureSnapshot", ["a", "thr-a"])) as typeof live;
    await port("mailboxSync.emitQueue", ["a"]);
    copy.messages.push({ id: "a1", author: "assistant", turnId: "t1", text: "Done" });
    copy.activeTurnId = null;
    await port("conversation.$putSnapshot", ["a", "thr-a", copy]);
    const queued = JSON.parse(JSON.stringify(copy)) as typeof live;
    queued.messages.pop();
    await port("conversation.emitConversation", [queued, null, null]);
    await port("conversation.emitConversation", [copy, "turn.completed", { turnId: "t1" }]);

    expect(live.messages.map((message) => message.id)).toEqual(["d1", "d2", "a1"]);
    expect(live.messages[0]).toMatchObject({ delivery: { status: "completed" } });
    expect(live).toMatchObject({ activeTurnId: null, revision: 5 });
    expect(emitted).toEqual([
      [true, undefined, { activeTurnId: null, messageCount: 1 }, ["d1", "d2", "a1"]],
      [true, "turn.completed", { turnId: "t1" }, ["d1", "d2", "a1"]],
    ]);
  });

  it("stores the engine's turn end when the app reads the chat while the engine ends the turn", async () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-rust-turn-end-"));
    const database = new CodeBotDatabase(dir);
    try {
      await Effect.runPromise(database.initialize());
      const at = "2026-10-01T09:00:00.000Z";
      const agent = { id: "ag", name: "Alpha", model: "gpt-5", threadId: "th1", updatedAt: at, provider: "codex" };
      database.replaceAgents("roster:1", [agent] as never, "agents.synced");
      const message = (id: string, author: string, status: string, text: string) =>
        ({ id, turnId: "t1", author, status, text, createdAt: at }) as ConversationMessage;
      database.persistConversation(
        {
          agentId: "ag",
          threadId: "th1",
          activeTurnId: "t1",
          revision: 0,
          messages: [message("u1", "user", "completed", "Use the tools."), message("a1", "agent", "streaming", "Wor")],
        },
        "conversation.updated",
        {},
      );
      const store = { database, get: () => agent, existing: () => Effect.succeed(agent) };
      const conversation = new ConversationRuntime(
        store as never,
        () => undefined,
        () => [agent as never],
      );
      const mailboxSync = { syncMailboxMessages: () => undefined };
      const reader = new ConversationReader({
        store: store as never,
        conversation,
        mailboxSync: mailboxSync as never,
        hooks: { emit: () => undefined, saveStreamedText: () => undefined, listAgents: () => [agent as never] },
      });
      const r = fakeRust();
      const base = deps().deps as unknown as Record<string, Record<string, unknown>>;
      const routeDeps = {
        ...base,
        conversation: {
          ...base.conversation,
          agentForThread: (threadId: string) => (threadId === "th1" ? "ag" : undefined),
          ensureSnapshot: (agentId: string, threadId: string | null) => conversation.ensureSnapshot(agentId, threadId),
          emitConversation: (snapshot: ConversationSnapshot, eventType?: string, detail?: unknown) =>
            conversation.emitConversation(snapshot, eventType, detail),
        },
        mailboxSync,
      };
      const turns = new RustTurnRoute({ rust: r.rust, ts: fakeTs().ts, deps: routeDeps as never, home: "/home/u" });
      await turns.ready;
      const notice = message("t1:memory-changes", "system", "completed", "Memory: 1 saved, 0 updated, 0 forgotten.");
      let readDuringTheEnd: string | null | undefined;
      r.replies.handleNotification = async (params) => {
        const port = async (name: string, args: unknown[]) => {
          const sent = structuredClone(args);
          const answer = await r.hostCall({ ctx: params.ctx as string, name, args: sent });
          return JSON.parse(JSON.stringify(answer ?? null)) as unknown;
        };
        const copy = (await port("conversation.ensureSnapshot", ["ag", "th1"])) as ConversationSnapshot;
        copy.activeTurnId = null;
        Object.assign(copy.messages[1] as object, { status: "completed", text: "Work done." });
        await port("conversation.$putSnapshot", ["ag", "th1", copy]);
        await Effect.runPromise(reader.read("ag"));
        readDuringTheEnd = conversation.snapshot("ag")?.activeTurnId;
        copy.messages.push(notice);
        await port("conversation.$putSnapshot", ["ag", "th1", copy]);
        await port("conversation.emitConversation", [copy, "turn.completed", { turnId: "t1", status: "completed" }]);
        return { status: "ok", result: null };
      };
      await Effect.runPromise(turns.handleNotification(started("th1", "t2"), client()));

      expect(readDuringTheEnd).toBe("t1");
      const stored = database.readConversation("ag", "th1");
      expect(stored.activeTurnId).toBeNull();
      expect(stored.messages.map((each) => [each.id, each.status, each.text])).toEqual([
        ["u1", "completed", "Use the tools."],
        ["a1", "completed", "Work done."],
        ["t1:memory-changes", "completed", "Memory: 1 saved, 0 updated, 0 forgotten."],
      ]);
      const live = conversation.snapshot("ag");
      expect(live?.activeTurnId).toBeNull();
      expect(live?.messages.map((each) => each.id)).toEqual(["u1", "a1", "t1:memory-changes"]);
      turns.close();
      conversation.dispose();
    } finally {
      database.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reports an engine error value to the app as an Error with its message", async () => {
    const { hostCall, usageCalls } = await route();
    await hostCall({ ctx: null, name: "hooks.emitError", args: ["turn_completion_failed", { $error: "Lost." }, "a"] });
    const [, code, error, agentId] = usageCalls[0] ?? [];
    expect(code).toBe("turn_completion_failed");
    expect(error).toBeInstanceOf(Error);
    expect((error as Error).message).toBe("Lost.");
    expect(agentId).toBe("a");
  });

  it("reports a failed usage write itself", async () => {
    const { hostCall, usageCalls } = await route();
    await hostCall({
      ctx: null,
      name: "usage.collect",
      args: [
        { id: "a", model: "m" },
        { id: "s", provider: "codex", createdAt: "x" },
        "turn/started",
        { turn: { id: "t1" } },
      ],
    });
    expect(usageCalls[0]?.[0]).toBe("emitError");
    expect(usageCalls[0]?.[1]).toBe("usage_collection_failed");
  });

  it("runs the no-update requests and failure reports of its turns in the engine", async () => {
    const { turns, replies, requests, calls } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.requestNoUpdate = () => ({ status: "ok", result: "quiet", probe: { quietChannel: ["t1"] }, probeSeq: 4 });
    expect(await Effect.runPromise(turns.requestNoUpdate("a", "thr-a", "t1", true))).toBe("quiet");
    expect(requests.find((r) => r.method === "requestNoUpdate")?.params).toMatchObject({
      agentId: "a",
      threadId: "thr-a",
      turnId: "t1",
      channelRun: true,
    });
    expect(turns.quietChannelTurn("t1")).toBe(true);
    replies.reportRoutineFailure = () => ({ status: "ok", result: true });
    expect(await Effect.runPromise(turns.reportRoutineFailure("a", "t1", "no inbox"))).toBe(true);
    expect(requests.find((r) => r.method === "reportRoutineFailure")?.params).toMatchObject({
      reason: "no inbox",
      channelRun: false,
    });
    expect(calls.filter((c) => c.method === "requestNoUpdate" || c.method === "reportRoutineFailure")).toEqual([]);
    expect(turns.handedOver().size).toBe(0);
    expect(await Effect.runPromise(turns.requestNoUpdate("a", "thr-a", "ts-turn"))).toBe("quiet");
    expect(calls.find((c) => c.method === "requestNoUpdate")?.args).toEqual(["a", "thr-a", "ts-turn", false]);
  });

  it("fails a no-update request that the engine failed, and hands over one it could not run", async () => {
    const { turns, replies, calls } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.requestNoUpdate = () => ({ status: "failed", message: "the mailbox could not be read" });
    const exit = await Effect.runPromiseExit(turns.requestNoUpdate("a", "thr-a", "t1"));
    expect(Exit.isFailure(exit)).toBe(true);
    expect(String(Exit.isFailure(exit) ? exit.cause : "")).toContain("the mailbox could not be read");
    expect(turns.handedOver().size).toBe(0);
    replies.requestNoUpdate = () => ({ status: "unsupported", reason: "not here" });
    expect(await Effect.runPromise(turns.requestNoUpdate("a", "thr-a", "t1"))).toBe("quiet");
    expect(turns.handedOver().get("no-update request")).toBe(1);
    expect(calls.find((c) => c.method === "requestNoUpdate")?.args).toEqual(["a", "thr-a", "t1", false]);
  });

  it("runs the finish checks the engine starts and reports their results", async () => {
    const seen: unknown[][] = [];
    const { turns, replies, requests } = await route({
      checkFinish: (agentId, input) => {
        seen.push([agentId, input]);
        return Effect.succeed({ verdict: "missing", missing: ["tests"] });
      },
    });
    replies.handleNotification = () => ({
      status: "ok",
      result: null,
      probe: { checks: ["t1"] },
      probeSeq: 2,
      checks: [{ turnId: "t1", agentId: "a", input: { request: ["fix it"] } }],
    });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t-old"), client()));
    expect(requests.filter((r) => r.method === "handleNotification")).toEqual([]);
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.handleNotification = () => ({
      status: "ok",
      result: null,
      probe: { checks: ["t1"] },
      probeSeq: 9,
      checks: [{ turnId: "t1", agentId: "a", input: { request: ["fix it"] } }],
    });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), client()));
    await new Promise((resolve) => setTimeout(resolve, 0));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(seen).toEqual([["a", { request: ["fix it"] }]]);
    expect(requests.find((r) => r.method === "finishCheckDone")?.params).toMatchObject({
      turnId: "t1",
      result: { verdict: "missing", missing: ["tests"] },
    });
  });

  it("stops a finish check that its turn no longer waits for", async () => {
    let interrupted = false;
    const { turns, replies, requests, emitChanged } = await route({
      checkFinish: () => Effect.never.pipe(Effect.onInterrupt(() => Effect.sync(() => (interrupted = true)))),
    });
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.handleNotification = () => ({
      status: "ok",
      result: null,
      probe: { checks: ["t1"] },
      probeSeq: 3,
      checks: [{ turnId: "t1", agentId: "a", input: {} }],
    });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), client()));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(interrupted).toBe(false);
    emitChanged({
      cause: "check",
      reply: { status: "ok", result: { pending: false }, probe: { checks: [], ended: ["t1"] }, probeSeq: 4 },
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(interrupted).toBe(true);
    expect(turns.hasEnded("t1")).toBe(true);
    expect(requests.filter((r) => r.method === "finishCheckDone")).toEqual([]);
  });

  it("keeps the newest probe sections when replies arrive late", async () => {
    const { turns, replies, emitChanged } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
      probeSeq: 1,
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    emitChanged({
      cause: "timer",
      reply: { status: "ok", result: null, probe: { ended: ["t1"], running: {} }, probeSeq: 3 },
    });
    replies.handleNotification = () => ({ status: "ok", result: null, probe: { ended: [] }, probeSeq: 2 });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), client()));
    expect(turns.hasEnded("t1")).toBe(true);
  });

  it("owns channel and messaging-lane turns only with the channels part", async () => {
    const without = await route({ channelThreads: ["thr-b"] });
    await Effect.runPromise(without.turns.handleNotification(started("thr-b", "t2"), client()));
    expect(without.requests.filter((r) => r.method === "handleNotification")).toEqual([]);
    const withChannels = await route({ channelThreads: ["thr-b"], parts: ["channels"] });
    await Effect.runPromise(withChannels.turns.handleNotification(started("thr-b", "t2"), client()));
    expect(withChannels.requests.filter((r) => r.method === "handleNotification")).toHaveLength(1);
    expect(withChannels.calls.filter((c) => c.method === "handleNotification")).toEqual([]);
  });

  it("answers the channel reads of its turns from the probe", async () => {
    const { turns, replies, requests, calls } = await route({ channelThreads: ["thr-a"], parts: ["channels"] });
    replies.handleNotification = (params) => {
      const id = (params.source as { id: string }).id;
      return {
        status: "ok",
        result: null,
        probe: {
          ...running("t1", id),
          states: {
            t1: { turnId: "t1", running: { client: { $client: id }, narration: "m1", narrationStepKnown: false } },
          },
          quietChannel: ["t1"],
          channelNotes: { t1: ["m0"] },
        } as TurnProbe,
        probeSeq: 1,
      };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    expect(turns.channelNote("t1", "m0")).toBe("result");
    expect(turns.channelNote("t1", "m1")).toBe("pending");
    expect(turns.channelNote("t1", "m2")).toBe("running");
    expect(turns.quietChannelTurn("t1")).toBe(true);
    let release: () => void = () => undefined;
    replies.keepChannelTurnAnswers = () =>
      new Promise((resolve) => {
        release = () => resolve({ status: "ok", result: null, probe: { quietChannel: [] }, probeSeq: 2 });
      });
    turns.keepChannelTurnAnswers("t1");
    expect(turns.quietChannelTurn("t1")).toBe(false);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.find((r) => r.method === "keepChannelTurnAnswers")?.params).toEqual({ args: ["t1"] });
    release();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(turns.quietChannelTurn("t1")).toBe(false);
    expect(calls.find((c) => c.method === "keepChannelTurnAnswers")?.args).toEqual(["t1"]);
    expect(turns.channelNote("ts-turn", "m0")).toBeUndefined();
    expect(calls.find((c) => c.method === "channelNote")?.args).toEqual(["ts-turn", "m0"]);
  });

  it("ends the turns of a closed provider in both loops", async () => {
    const { turns, replies, requests, calls } = await route();
    const source = client();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    replies.interruptTurnsOf = () => ({
      status: "ok",
      result: [{ turnId: "t1", kept: false }],
      probe: { running: {} },
    });
    await Effect.runPromise(turns.interruptTurnsOf(source, { keepRecoverable: true }));
    expect(requests.find((r) => r.method === "interruptTurnsOf")?.params).toMatchObject({ keepRecoverable: true });
    expect(calls.find((c) => c.method === "interruptTurnsOf")?.args).toEqual([source, { keepRecoverable: true }]);
    expect(turns.turnStartedAt("t1")).toBeNull();
    await Effect.runPromise(turns.interruptTurnsOf(client()));
    expect(requests.filter((r) => r.method === "interruptTurnsOf")).toHaveLength(1);
  });

  it("lets the engine settle its orphaned turns, and the TypeScript loop its own", async () => {
    const { turns, replies, requests, calls } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.settleOrphanedTurn = () => ({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    await Effect.runPromise(turns.settleOrphanedTurn("a", "thr-a", "t1", "interrupted"));
    expect(requests.find((r) => r.method === "settleOrphanedTurn")?.params).toMatchObject({
      agentId: "a",
      threadId: "thr-a",
      turnId: "t1",
      terminal: "interrupted",
    });
    expect(calls.filter((c) => c.method === "settleOrphanedTurn")).toEqual([]);
    expect(turns.hasEnded("t1")).toBe(true);
    await Effect.runPromise(turns.settleOrphanedTurn("a", "thr-a", "ts-turn", "failed"));
    expect(calls.find((c) => c.method === "settleOrphanedTurn")?.args).toEqual(["a", "thr-a", "ts-turn", "failed"]);
  });

  it("settles on the TypeScript loop when the engine cannot", async () => {
    const { turns, replies, calls } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: running("t1", (params.source as { id: string }).id),
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    replies.settleOrphanedTurn = () => ({ status: "unsupported", reason: "x" });
    await Effect.runPromise(turns.settleOrphanedTurn("a", "thr-a", "t1", "failed"));
    expect(calls.find((c) => c.method === "settleOrphanedTurn")?.args).toEqual(["a", "thr-a", "t1", "failed"]);
    expect(turns.handedOver().get("settle")).toBe(1);
  });

  it("sends Codex child threads to the loop that knows their parent and reads children from the probe", async () => {
    const { turns, replies, requests, calls } = await route();
    const parent = client();
    const child = client();
    let childId = "";
    replies.handleNotification = (params) => {
      const id = (params.source as { id: string }).id;
      return {
        status: "ok",
        result: null,
        probe: {
          ...running("t1", id),
          codexChildren: { "child-thread": { agentId: "a", threadId: "thr-a", turnId: "t1" } },
          codexChildTurns: (childId ? { "child-thread": { turnId: "ct", clientId: childId } } : {}) as Record<
            string,
            { turnId: string; clientId: string }
          >,
          subagents: [{ agentId: "a", turnId: "t1", running: 1, since: 7 }],
        },
      };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), parent));
    await Effect.runPromise(turns.handleNotification(started("child-thread", "ct"), child));
    const childSource = (requests[2]?.params as { source?: { id?: string } } | undefined)?.source?.id;
    expect(childSource).toBeTypeOf("string");
    childId = childSource ?? "";
    await Effect.runPromise(
      turns.handleNotification({ method: "item/started", params: { threadId: "child-thread", turnId: "ct" } }, child),
    );
    expect(requests.filter((r) => r.method === "handleNotification")).toHaveLength(3);
    expect(calls.filter((c) => c.method === "handleNotification")).toEqual([]);
    expect(turns.codexSubagentParent("child-thread")).toEqual({ agentId: "a", threadId: "thr-a", turnId: "t1" });
    expect(turns.subagentTurns(new Set(["a"]))).toEqual([{ agentId: "a", turnId: "t1", running: 1, since: 7 }]);
    turns.workingCodexChildren("a", "t1");
    expect(calls.filter((c) => c.method === "workingCodexChildren")).toHaveLength(1);
    replies.handleNotification = () => ({
      status: "ok",
      result: null,
      probe: {
        running: {},
        codexChildren: { "child-thread": { agentId: "a", threadId: "thr-a", turnId: "t1" } },
        codexChildTurns: { "child-thread": { turnId: "ct", clientId: childId } },
      },
    });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), parent));
    expect(turns.workingCodexChildren("a", "t1")).toEqual([{ threadId: "child-thread", turnId: "ct", client: child }]);
    expect(calls.filter((c) => c.method === "workingCodexChildren")).toHaveLength(1);
  });

  it("merges failed turns and keeps the writes of both loops", async () => {
    const { turns, replies, requests, calls } = await route();
    replies.handleNotification = (params) => ({
      status: "ok",
      result: null,
      probe: { ...running("t1", (params.source as { id: string }).id), failed: [["a", "t1"]] },
    });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    expect([...turns.failedTurns()]).toEqual([
      ["ts-agent", "ts-turn"],
      ["a", "t1"],
    ]);
    turns.acknowledgeFailedTurn("a", "t1");
    turns.deliveriesStarting(["d1"], { pickedAt: 5, providerStartMs: null } as never);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect([...turns.failedTurns()]).toEqual([["ts-agent", "ts-turn"]]);
    expect(requests.map((r) => r.method)).toContain("acknowledgeFailedTurn");
    expect(requests.find((r) => r.method === "deliveriesStarting")?.params).toEqual({
      deliveryIds: ["d1"],
      pickedAt: 5,
    });
    expect(calls.map((c) => c.method)).toEqual(expect.arrayContaining(["acknowledgeFailedTurn", "deliveriesStarting"]));
  });

  it("uses only the TypeScript loop when the engine does not start", async () => {
    const { turns, requests, calls } = await route({ initFails: true });
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    expect(requests.map((r) => r.method)).toEqual(["init"]);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(1);
  });

  it("stops using Rust after the sidecar connection is lost", async () => {
    const { turns, requests, calls, lose } = await route();
    lose();
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    expect(requests.filter((r) => r.method === "handleNotification")).toEqual([]);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(1);
  });

  it("hands its running turns to the TypeScript loop when an engine request fails", async () => {
    const { turns, replies, calls, requests } = await route();
    const source = client();
    replies.handleNotification = (params) => {
      const id = (params.source as { id: string }).id;
      const state = {
        turnId: "t1",
        running: { client: { $client: id, provider: "codex" }, agentId: "a", threadId: "thr-a", produced: true },
        marks: [],
        values: {},
        items: [],
      };
      return { status: "ok", result: null, probe: { ...running("t1", id), states: { t1: state } } as TurnProbe };
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    replies.handleNotification = () => {
      throw Object.assign(new Error("runtime:turns.handleNotification took longer than 30000 ms."), {
        name: "RustBridgeTimeoutError",
      });
    };
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    const methods = calls.map((c) => c.method);
    expect(methods.filter((m) => m === "adoptTurn" || m === "handleNotification")).toEqual([
      "adoptTurn",
      "handleNotification",
    ]);
    expect(calls.find((c) => c.method === "adoptTurn")?.args[1]).toBe(source);
    expect(turns.handedOver().get("engineFailed")).toBe(1);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.filter((r) => r.method === "dropTurn")).toEqual([]);
    expect(turns.turnStartedAt("t1")).toBeNull();
  });

  it("counts a turn as started from the moment its start event arrives", async () => {
    const { turns, replies } = await route();
    const source = client();
    let answer: (reply: Reply) => void = () => undefined;
    replies.handleNotification = () => new Promise<Reply>((resolve) => (answer = resolve));
    const handled = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(turns.turnStartedAt("t1")).toEqual(expect.any(Number));
    answer({ status: "ok", result: null, probe: running("t1", "c1", 1234) });
    await handled;
    expect(turns.turnStartedAt("t1")).toBe(1234);
    replies.handleNotification = () => ({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    await Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    expect(turns.turnStartedAt("t1")).toBeNull();
  });

  it("does not count a start that a requested compaction may claim, or a thread of no agent", async () => {
    const { turns, replies } = await route({ compactionThreads: ["thr-a"] });
    const pending: ((reply: Reply) => void)[] = [];
    replies.handleNotification = () => new Promise<Reply>((resolve) => pending.push(resolve));
    const first = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    const second = Effect.runPromise(turns.handleNotification(started("thr-x", "t2"), client()));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(turns.turnStartedAt("t1")).toBeNull();
    expect(turns.turnStartedAt("t2")).toBeNull();
    for (const resolve of pending.splice(0)) resolve({ status: "ok", result: null });
    await new Promise((resolve) => setTimeout(resolve, 0));
    for (const resolve of pending.splice(0)) resolve({ status: "ok", result: null });
    await Promise.all([first, second]);
  });

  it("takes a provider request that arrives while the engine starts a turn after the start", async () => {
    const { turns, replies } = await route();
    const source = client();
    const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
    let answer: (reply: Reply) => void = () => undefined;
    replies.handleNotification = () => new Promise<Reply>((resolve) => (answer = resolve));
    const starting = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    const seen: unknown[] = [];
    turns.afterEarlierEvents(() => seen.push(["request", turns.turnStartedAt("t1"), turns.hasEnded("t1")]));
    await tick();
    expect(seen).toEqual([]);
    answer({ status: "ok", result: null, probe: running("t1", "c1", 1234) });
    await starting;
    await tick();
    expect(seen).toEqual([["request", 1234, false]]);
    const ending = Effect.runPromise(turns.handleNotification(completed("thr-a", "t1"), source));
    turns.afterEarlierEvents(() => seen.push(["after the end", turns.turnStartedAt("t1"), turns.hasEnded("t1")]));
    await tick();
    expect(seen).toHaveLength(1);
    answer({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    await ending;
    await tick();
    expect(seen).toEqual([
      ["request", 1234, false],
      ["after the end", null, true],
    ]);
  });

  it("routes no event while the TypeScript loop holds earlier events", async () => {
    const { turns, requests, gate } = await route();
    const order: string[] = [];
    gate.held = [];
    const handled = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    turns.afterEarlierEvents(() => order.push("request"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.filter((r) => r.method === "handleNotification")).toEqual([]);
    expect(order).toEqual([]);
    const held = gate.held;
    gate.held = null;
    for (const run of held) run();
    await handled;
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.filter((r) => r.method === "handleNotification")).toHaveLength(1);
    expect(order).toEqual(["request"]);
  });

  it("interrupts a turn whose start is still in the queue when its provider is lost", async () => {
    const { turns, replies, requests, calls } = await route();
    const source = client();
    let answer: (reply: Reply) => void = () => undefined;
    replies.handleNotification = (params) =>
      new Promise<Reply>(
        (resolve) =>
          (answer = (reply) => resolve({ ...reply, probe: running("t1", (params.source as { id: string }).id, 1234) })),
      );
    replies.interruptTurnsOf = () => ({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    const starting = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), source));
    const interrupting = Effect.runPromise(turns.interruptTurnsOf(source, { keepRecoverable: true }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.filter((r) => r.method === "interruptTurnsOf")).toEqual([]);
    expect(calls.filter((c) => c.method === "interruptTurnsOf")).toEqual([]);
    answer({ status: "ok", result: null });
    await Promise.all([starting, interrupting]);
    expect(requests.map((r) => r.method).filter((m) => m !== "init")).toEqual([
      "handleNotification",
      "interruptTurnsOf",
    ]);
    expect(calls.filter((c) => c.method === "interruptTurnsOf")).toHaveLength(1);
    expect(turns.turnStartedAt("t1")).toBeNull();
    expect(turns.hasEnded("t1")).toBe(true);
  });

  it("settles a turn whose start is still in the queue on the loop that takes the start", async () => {
    const { turns, replies, requests, calls } = await route();
    let answer: (reply: Reply) => void = () => undefined;
    replies.handleNotification = () => new Promise<Reply>((resolve) => (answer = resolve));
    replies.settleOrphanedTurn = () => ({ status: "ok", result: null, probe: { running: {}, ended: ["t1"] } });
    const starting = Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    const settling = Effect.runPromise(turns.settleOrphanedTurn("a", "thr-a", "t1", "interrupted"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(requests.filter((r) => r.method === "settleOrphanedTurn")).toEqual([]);
    answer({ status: "ok", result: null, probe: running("t1", "c1", 1234) });
    await Promise.all([starting, settling]);
    expect(requests.map((r) => r.method).filter((m) => m !== "init")).toEqual([
      "handleNotification",
      "settleOrphanedTurn",
    ]);
    expect(calls.filter((c) => c.method === "settleOrphanedTurn")).toEqual([]);
    expect(turns.hasEnded("t1")).toBe(true);
  });

  it("settles on the TypeScript loop at once when no start of the turn waits", async () => {
    const { turns, requests, calls } = await route();
    await Effect.runPromise(turns.settleOrphanedTurn("a", "thr-a", "t9", "failed"));
    expect(requests.filter((r) => r.method === "settleOrphanedTurn")).toEqual([]);
    expect(calls.filter((c) => c.method === "settleOrphanedTurn")).toHaveLength(1);
  });

  it("falls back to TypeScript when the engine request fails", async () => {
    const { turns, replies, calls, requests } = await route();
    replies.handleNotification = () => {
      throw new Error("timeout");
    };
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t1"), client()));
    await Effect.runPromise(turns.handleNotification(started("thr-a", "t2"), client()));
    expect(requests.filter((r) => r.method === "handleNotification")).toHaveLength(1);
    expect(calls.filter((c) => c.method === "handleNotification")).toHaveLength(2);
  });
});

describe("TurnLifecycle.adoptTurn", () => {
  it("carries on with the state of a handed-over turn", async () => {
    const { TurnLifecycle } = await import("./turn-lifecycle");
    const loop = new TurnLifecycle({ mailbox: { useTaskRunsInProvider: () => undefined } } as never);
    const source = client();
    loop.adoptTurn(
      {
        turnId: "t1",
        running: {
          agentId: "a",
          threadId: "thr-a",
          startedAt: 1234,
          sentAt: null,
          start: null,
          firstOutputAt: null,
          produced: true,
          acted: false,
          carriedHistory: false,
          workedBesidesReaction: false,
          compacted: false,
          startedBackgroundWork: false,
          narration: "m1",
          narrationStepKnown: false,
          narrationOpenTools: [],
          openTools: ["tool"],
          failureReports: [],
          lastEventAt: 1300,
          unprompted: false,
          reports: { r: "x" },
          continues: [],
        },
        marks: ["quietChannelTurns"],
        values: { channelResultNotes: ["m0"] },
        items: [],
      },
      source,
    );
    expect(loop.turnStartedAt("t1")).toBe(1234);
    expect(loop.earliestRunningTurnStartedAt()).toBe(1234);
    expect(loop.quietChannelTurn("t1")).toBe(true);
    expect(loop.channelNote("t1", "m0")).toBe("result");
    expect(loop.channelNote("t1", "m1")).toBe("pending");
    expect(loop.channelNote("t1", "other")).toBe("running");
  });
});

describe("TurnLifecycle turn start", () => {
  async function startingLoop(claim: Promise<boolean>, requested = false) {
    const { TurnLifecycle } = await import("./turn-lifecycle");
    const loop = new TurnLifecycle({
      mailbox: { useTaskRunsInProvider: () => undefined },
      store: { get: () => undefined },
      conversation: { agentForThread: () => "a" },
      compaction: {
        requested: () => requested,
        claimTurn: () => Effect.promise(() => claim),
        beginTurn: () => Effect.void,
      },
    } as never);
    const handled = Effect.runPromiseExit(loop.handleNotification(started("thr-a", "t1") as never, client()));
    await new Promise((resolve) => setTimeout(resolve, 0));
    return { loop, handled };
  }

  it("counts a turn as started while the context budget still decides on it", async () => {
    let claim: (claimed: boolean) => void = () => undefined;
    const { loop, handled } = await startingLoop(new Promise((resolve) => (claim = resolve)));
    expect(loop.turnStartedAt("t1")).toEqual(expect.any(Number));
    expect(loop.turnStartedAt("t2")).toBeNull();
    claim(true);
    expect(Exit.isSuccess(await handled)).toBe(true);
    expect(loop.turnStartedAt("t1")).toBeNull();
  });

  it("does not count the turn of a requested compaction before the budget decides", async () => {
    let claim: (claimed: boolean) => void = () => undefined;
    const { loop, handled } = await startingLoop(new Promise((resolve) => (claim = resolve)), true);
    expect(loop.turnStartedAt("t1")).toBeNull();
    claim(true);
    await handled;
    expect(loop.turnStartedAt("t1")).toBeNull();
  });

  it("forgets the start when the budget call fails", async () => {
    let fail: (error: Error) => void = () => undefined;
    const { loop, handled } = await startingLoop(new Promise((_resolve, reject) => (fail = reject)));
    expect(loop.turnStartedAt("t1")).toEqual(expect.any(Number));
    fail(new Error("sidecar gone"));
    expect(Exit.isFailure(await handled)).toBe(true);
    expect(loop.turnStartedAt("t1")).toBeNull();
  });
});

describe("typeScriptTurnLoop", () => {
  it("is the TypeScript loop, with its tool-call operations as Effects", async () => {
    class Loop {
      readonly #quiet = new Set(["t1"]);
      quietChannelTurn(turnId: string): boolean {
        return this.#quiet.has(turnId);
      }
      requestNoUpdate(_agentId: string, _threadId: string, turnId: string, channelRun = false) {
        return channelRun && this.#quiet.has(turnId) ? ("quiet" as const) : null;
      }
      reportRoutineFailure(_agentId: string, turnId: string) {
        return this.#quiet.has(turnId);
      }
      get fileHistory() {
        return "history";
      }
    }
    const loop = typeScriptTurnLoop(new Loop() as never);
    expect(loop.quietChannelTurn("t1")).toBe(true);
    const { quietChannelTurn } = loop;
    expect(quietChannelTurn("t2")).toBe(false);
    expect(loop.fileHistory as unknown).toBe("history");
    expect(await Effect.runPromise(loop.requestNoUpdate("a", "thr", "t1", true))).toBe("quiet");
    expect(await Effect.runPromise(loop.reportRoutineFailure("a", "t2", "x"))).toBe(false);
  });
});
