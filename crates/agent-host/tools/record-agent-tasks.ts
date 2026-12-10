// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/agent-tasks.json: what the Electron app gives for the task threads, the waits and the message
// pins of the agent host (AGENT-TASKS).
//
// Each scenario runs on a temporary folder with the REAL AgentStore, CodeBotDatabase, ConversationRuntime,
// AgentThreadStore, AgentTasks, AgentWaits (with AgentWaitStore) and MessagePins. The parts that the Rust host does not
// have yet are given as its stand-ins give them (threads/deps.rs): an empty mailbox (no deliveries, no requests; a
// write that would need it fails with `error.app.notReady`), no drain, no routines, no reader, no compaction. The thin
// glue of AgentService (listTasks, readTaskPage, readTaskAround, renameTask, reopenTask, closeTask, deleteTask,
// listWaits, cancelWait, setMessagePinned through runMessagePin, and `#emit` with its `tasks.event` stage) is copied
// from agent-service.ts with those stand-ins.
//
// After each step the file keeps the result or the error ({ message, reference }, as the local handler throws it:
// `runCauseEffect` throws the cause) and the agent events that the step sent, in order.
//
// Faked in this process only: `Date` and `setTimeout` (a fake clock; "advance" fires the due timers in due order) and,
// after the agents are made, `randomUUID` (t1, t2, ...) except in the harness steps (`HARNESS_OPS`). Agent ids are
// real UUIDs: both sides write them as <uuid:n> (n in the order of first appearance).
// Run from the repo root:  ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/agent-host/tools/record-agent-tasks.ts
import { mock } from "bun:test";
import * as realCrypto from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));

let fakeIds = false;
const HARNESS_OPS = new Set(["ensureThread", "seed", "setActiveTurn", "restart"]);
let uuids = 0;
const realRandomUUID = realCrypto.randomUUID.bind(realCrypto);
const realExports = { ...realCrypto };
mock.module("node:crypto", () => ({
  ...realExports,
  randomUUID: () => (fakeIds ? `t${++uuids}` : realRandomUUID()),
}));

// ---- fake clock ----
const START = 1_765_000_000_000;
let now = START;
const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [any]));
  }
  static now() {
    return now;
  }
}
(globalThis as any).Date = FakeDate;
let seq = 0;
let timers: { seq: number; due: number; fn: () => void; cleared: boolean }[] = [];
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = typeof ms === "number" && ms >= 1 && ms <= 2147483647 ? ms : 1;
  const timer = {
    seq: ++seq,
    due: now + delay,
    fn,
    cleared: false,
    unref() {
      return timer;
    },
    ref() {
      return timer;
    },
    hasRef() {
      return false;
    },
  };
  timers.push(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: any) => {
  if (timer && typeof timer === "object" && "seq" in timer) timer.cleared = true;
};
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setImmediate(resolve));
};

const { Effect, Option, Scope } = await import("effect");
const { AgentStore } = await import(join(root, "src/backend/agent-store.ts"));
const { CodeBotDatabase } = await import(join(root, "src/backend/codebot-database.ts"));
const { ConversationRuntime } = await import(join(root, "src/backend/agent/conversation-runtime.ts"));
const { AgentThreadStore } = await import(join(root, "src/backend/agent-threads/agent-thread-store.ts"));
const { AgentTasks } = await import(join(root, "src/backend/agent-tasks/agent-tasks.ts"));
const { AgentWaits } = await import(join(root, "src/backend/agent-waits/agent-waits.ts"));
const { AgentWaitStore } = await import(join(root, "src/backend/agent-waits/agent-wait-store.ts"));
const { MessagePins } = await import(join(root, "src/backend/agent/message-pins.ts"));
const { runMessagePin } = await import(join(root, "src/main/message-pin-refusal.ts"));
const { runCauseEffect } = await import(join(root, "src/backend/effect-boundary.ts"));
const { MailboxStore } = await import(join(root, "src/backend/mailbox-store.ts"));
const { errorReference } = await import(join(root, "packages/user-errors/src/reference.ts"));
const { sourceText } = await import("@codebot/i18n/source");
const { AGENT_TASK_LIMIT_DEFAULT } = await import(join(root, "packages/contracts/src/ipc-agent-tasks.ts"));

const NOT_READY = () => new Error(sourceText("error.app.notReady"));

/// The REAL mailbox (its Rust port has landed), with the stand-ins that threads/deps.rs still gives: `enqueue` (its
/// `#queued` would need the queue sync and the drain here) and the generated copies of a branch
/// (`stageGeneratedCopy`, `persistGeneratedAttachmentsWith`).
function realMailbox(mailbox: any): any {
  const standIns: Record<string, unknown> = {
    enqueue: () => Effect.fail({ cause: NOT_READY() }),
    stageGeneratedCopy: () => Effect.fail({ cause: NOT_READY() }),
    persistGeneratedAttachmentsWith: (staged: string[], _type: string, write: () => unknown) => {
      if (staged.length === 0) return write();
      throw NOT_READY();
    },
  };
  return new Proxy(mailbox, {
    get(target, key) {
      if (typeof key === "string" && key in standIns) return standIns[key];
      const value = Reflect.get(target, key, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}

/// The empty mailbox of the earlier Rust stand-ins (kept for reference; the scenarios use [`realMailbox`]).
const emptyMailbox: any = {
  taskWork: () => new Map(),
  awaitedThreadRequests: () => [],
  laneActive: () => false,
  taskBusy: () => false,
  taskIdForDelivery: () => null,
  deliveryForKey: () => null,
  taskIdForKey: () => null,
  getDelivery: () => null,
  findDeliveriesByTurn: () => [],
  openTeammateRequestIds: () => [],
  openRequestsHeldByTask: () => [],
  requestSenderAgentId: () => null,
  taskRequesterIds: () => [],
  requestsLeftByTask: () => [],
  taskAwaitsTeammate: () => false,
  taskAwaitsAgent: () => false,
  unfinishedTaskDeliveries: () => [],
  queuedTaskMessages: () => [],
  enqueue: () => Effect.fail({ cause: NOT_READY() }),
  returnTaskAnswers: () => Effect.succeed(0),
  deleteTaskMessages: () => Effect.void,
  resolveAttachment: () => Effect.succeed(null),
  stageGeneratedCopy: () => Effect.fail({ cause: NOT_READY() }),
  discardStagedGeneratedAttachments: () => Effect.void,
  persistGeneratedAttachmentsWith: (staged: string[], _type: string, write: () => unknown) => {
    if (staged.length === 0) return write();
    throw NOT_READY();
  },
};

type Step = { op: string; args?: any[]; save?: string; key?: string };
type Scenario = {
  name: string;
  agents: { save: string; name: string; update?: Record<string, unknown> }[];
  steps: Step[];
};

const msg = (id: string, author: string, text: string, more: Record<string, unknown> = {}) => ({
  id,
  author,
  source: author === "user" ? "user" : "assistant",
  text,
  createdAt: "2025-12-06T05:46:40.000Z",
  status: "completed",
  ...more,
});

const scenarios: Scenario[] = [
  {
    name: "lifecycle",
    agents: [
      { save: "a1", name: "Ada", update: { taskLimit: 3 } },
      { save: "a2", name: "Bob" },
    ],
    steps: [
      { op: "list", args: ["${a1}"] },
      { op: "limit", args: ["${a1}"] },
      { op: "limit", args: ["${a2}"] },
      { op: "oneTurnAtATime", args: ["${a1}"] },
      { op: "create", args: ["${a1}", "   ", "user"] },
      { op: "create", args: ["${a1}", "  First line of the brief\nsecond line", "user"], save: "t1" },
      { op: "changed", args: ["${a1}"] },
      { op: "advance", args: [1000] },
      { op: "create", args: ["${a1}", "Plan the trip", "agent"], save: "t2" },
      { op: "advance", args: [1000] },
      { op: "create", args: ["${a1}", "x".repeat(200), "user"], save: "t3" },
      { op: "list", args: ["${a1}"] },
      { op: "openTaskIds", args: ["${a1}"] },
      { op: "threadId", args: ["${t1}"] },
      { op: "threadId", args: ["missing"] },
      { op: "taskForThread", args: ["${thread:t2}"] },
      { op: "isSideThread", args: ["${a1}", "${t1}"] },
      { op: "isSideThread", args: ["${a1}", "${t2}"] },
      { op: "isSideThread", args: ["${a2}", "${t1}"] },
      { op: "isPersonThread", args: ["${a1}", "${thread:t1}"] },
      { op: "isBranchThread", args: ["${thread:t1}"] },
      { op: "isRoutineThreadId", args: ["${thread:t1}"] },
      { op: "taskReport", args: ["${t1}"] },
      { op: "taskReport", args: ["${t2}"] },
      { op: "read", args: ["${a1}", "${t1}"] },
      { op: "read", args: ["${a2}", "${t1}"] },
      { op: "rename", args: ["${a1}", "${t1}", "  Renamed  "] },
      { op: "rename", args: ["${a1}", "${t1}", "   "] },
      { op: "rename", args: ["${a1}", "${t1}", "r".repeat(121)] },
      { op: "rename", args: ["${a2}", "${t1}", "Nope"] },
      { op: "failed", args: ["${t2}", "boom ".repeat(500)] },
      { op: "failed", args: ["missing", "boom"] },
      { op: "advance", args: [1000] },
      { op: "close", args: ["${a1}", "${t1}"] },
      { op: "close", args: ["${a1}", "missing"] },
      { op: "list", args: ["${a1}"] },
      { op: "archived", args: ["${a1}", null] },
      { op: "threadId", args: ["${t1}"] },
      { op: "waitThread", args: ["${a1}", "${t1}"] },
      { op: "list", args: ["${a1}"] },
      { op: "close", args: ["${a1}", "${t3}"] },
      { op: "reopen", args: ["${a1}", "${t3}"] },
      { op: "reopen", args: ["${a1}", "${t3}"] },
      { op: "advance", args: [1000] },
      { op: "close", args: ["${a1}", "${t2}"] },
      { op: "archived", args: ["${a1}", null] },
      { op: "archived", args: ["${a1}", { updatedAt: "${updated:t2}", threadId: "${thread:t2}" }] },
      { op: "delete", args: ["${a1}", "${t2}"] },
      { op: "delete", args: ["${a1}", "${t2}"] },
      { op: "list", args: ["${a1}"] },
      { op: "routineThread", args: ["${a1}", "routine-1", "Morning digest"], save: "r1" },
      { op: "routineThread", args: ["${a1}", "routine-1", "Morning digest"] },
      { op: "routineThread", args: ["${a1}", "routine-1", "Evening digest"] },
      { op: "isRoutineThreadId", args: ["${thread:r1}"] },
      { op: "isSideThread", args: ["${a1}", "${r1}"] },
      { op: "close", args: ["${a1}", "${r1}"] },
      { op: "routineThread", args: ["${a1}", "routine-1", "Evening digest"] },
      { op: "routineThread", args: ["${a1}", "routine-2", "   "] },
      { op: "list", args: ["${a1}"] },
    ],
  },
  {
    name: "events",
    agents: [{ save: "a1", name: "Ada" }],
    steps: [
      { op: "create", args: ["${a1}", "Watch events", "user"], save: "t1" },
      { op: "event", args: [{ type: "turn-started", agentId: "${a1}", threadId: "${thread:t1}", turnId: "turn-1" }] },
      {
        op: "event",
        args: [
          {
            type: "turn-progress",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            turnId: "turn-1",
            detail: "Reading files",
          },
        ],
      },
      {
        op: "event",
        args: [
          {
            type: "turn-progress",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            turnId: "turn-1",
            detail: "p".repeat(600),
          },
        ],
      },
      { op: "advance", args: [100] },
      { op: "advance", args: [100] },
      { op: "setActiveTurn", args: ["${a1}", "${t1}", "turn-1"] },
      {
        op: "event",
        args: [
          { type: "turn-progress", agentId: "${a1}", threadId: "${thread:t1}", turnId: "turn-1", detail: "Writing" },
        ],
      },
      { op: "list", args: ["${a1}"] },
      { op: "advance", args: [200] },
      {
        op: "event",
        args: [
          {
            type: "conversation-delta",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            revision: 3,
            messageId: "m1",
            delta: "Hi",
          },
        ],
      },
      {
        op: "event",
        args: [
          {
            type: "conversation-delta",
            agentId: "${a1}",
            threadId: "not-a-task",
            revision: 3,
            messageId: "m1",
            delta: "Hi",
          },
        ],
      },
      { op: "event", args: [{ type: "queue-changed", snapshot: { agentId: "${a1}", deliveries: [] } }] },
      { op: "awaitTurnEnd", args: ["${t1}", 15000], key: "w1" },
      { op: "awaitTurnEnd", args: ["${t1}", 15000], key: "w2" },
      { op: "advance", args: [5000] },
      { op: "setActiveTurn", args: ["${a1}", "${t1}", null] },
      {
        op: "event",
        args: [
          {
            type: "turn-completed",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            turnId: "turn-1",
            status: "failed",
            origin: "user",
          },
        ],
      },
      { op: "await", args: ["w1"] },
      { op: "await", args: ["w2"] },
      { op: "list", args: ["${a1}"] },
      { op: "awaitTurnEnd", args: ["${t1}", 15000], key: "w3" },
      { op: "advance", args: [15000] },
      { op: "await", args: ["w3"] },
      { op: "event", args: [{ type: "turn-started", agentId: "${a1}", threadId: "${thread:t1}", turnId: "turn-2" }] },
      {
        op: "event",
        args: [
          {
            type: "turn-completed",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            turnId: "turn-2",
            status: "completed",
            origin: "user",
            quiet: true,
          },
        ],
      },
      {
        op: "event",
        args: [
          {
            type: "turn-completed",
            agentId: "${a1}",
            threadId: "${thread:t1}",
            turnId: "turn-3",
            status: "interrupted",
            origin: "user",
            continues: true,
          },
        ],
      },
      { op: "list", args: ["${a1}"] },
      { op: "awaitTurnEnd", args: ["${t1}", 15000], key: "w4" },
      { op: "delete", args: ["${a1}", "${t1}"] },
      { op: "advance", args: [15000] },
      { op: "await", args: ["w4"] },
    ],
  },
  {
    name: "pages-and-branches",
    agents: [{ save: "a1", name: "Ada" }],
    steps: [
      { op: "ensureThread", args: ["${a1}"] },
      {
        op: "seed",
        args: [
          "${a1}",
          null,
          [
            msg("m1", "user", "Plan a trip to Rome"),
            msg("m2", "assistant", "Here is a plan", { reaction: "\u{1F44D}", replyToMessageId: "m1" }),
            msg("m3", "user", "Make it shorter"),
          ],
        ],
      },
      { op: "create", args: ["${a1}", "Side work", "user"], save: "t1" },
      {
        op: "seed",
        args: [
          "${a1}",
          "${t1}",
          [
            msg("s1", "user", "Side work"),
            msg("s2", "assistant", "Done"),
            msg("s3", "user", "More"),
            msg("s4", "assistant", "Done again"),
          ],
        ],
      },
      { op: "readPage", args: [{ agentId: "${a1}", taskId: "${t1}", beforeMessageId: "s4", limit: 2 }] },
      { op: "readPage", args: [{ agentId: "${a1}", taskId: "${t1}", beforeMessageId: "s2", limit: 0 }] },
      { op: "readPage", args: [{ agentId: "${a1}", taskId: "${t1}", beforeMessageId: "s1", limit: 0 }] },
      { op: "readPage", args: [{ agentId: "${a1}", taskId: "${t1}", beforeMessageId: "nope", limit: 5 }] },
      { op: "readAround", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "s2", limit: 2 }] },
      { op: "readAround", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "s4", limit: 50 }] },
      { op: "read", args: ["${a1}", "${t1}"] },
      { op: "branch", args: [{ agentId: "${a1}", taskId: null, messageId: "m2", requestId: "req-1" }], save: "b1" },
      { op: "branch", args: [{ agentId: "${a1}", taskId: null, messageId: "m2", requestId: "req-1" }] },
      { op: "branch", args: [{ agentId: "${a1}", taskId: null, messageId: "nope", requestId: "req-2" }] },
      { op: "branch", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "s2", requestId: "req-3" }], save: "b2" },
      { op: "branch", args: [{ agentId: "${a1}", taskId: "${b2}", messageId: "s2", requestId: "req-4" }], save: "b3" },
      { op: "branch", args: [{ agentId: "${a1}", taskId: "missing", messageId: "s2", requestId: "req-5" }] },
      { op: "isBranchThread", args: ["${thread:b1}"] },
      { op: "isSideThread", args: ["${a1}", "${b1}"] },
      { op: "read", args: ["${a1}", "${b1}"] },
      { op: "read", args: ["${a1}", "${b2}"] },
      { op: "list", args: ["${a1}"] },
      { op: "setActiveTurn", args: ["${a1}", "${t1}", "turn-9"] },
      { op: "branch", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "s2", requestId: "req-6" }] },
      { op: "delete", args: ["${a1}", "${t1}"] },
      { op: "setActiveTurn", args: ["${a1}", "${t1}", null] },
      { op: "delete", args: ["${a1}", "${t1}"] },
      { op: "list", args: ["${a1}"] },
    ],
  },
  {
    name: "tools",
    agents: [{ save: "a1", name: "Ada" }],
    steps: [
      {
        op: "tool",
        args: [
          { tool: "start_task", turnId: "turn-1", callId: "c1", arguments: { title: " ", brief: "x" } },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "start_task", turnId: "turn-1", callId: "c1", arguments: { title: "A", brief: "x", extra: 1 } },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "start_task", turnId: "turn-1", callId: "c1", arguments: { title: "A", brief: "x" } },
          { agentId: "${a1}", inExecutionThread: true, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          {
            tool: "start_task",
            turnId: "turn-1",
            callId: "c1",
            arguments: { title: "Research", brief: "Find three sources" },
          },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: ["p1"] },
        ],
      },
      { op: "list", args: ["${a1}"] },
      {
        op: "tool",
        args: [
          { tool: "message_task", turnId: "turn-1", callId: "c2", arguments: { taskId: "missing", text: "More" } },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "message_task", turnId: "turn-1", callId: "c2", arguments: { taskId: "x" } },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "close_task", turnId: "turn-1", callId: "c3", arguments: { taskId: "missing" } },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "close_task", turnId: "turn-1", callId: "c3", arguments: {} },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "close_task", turnId: "turn-1", callId: "c3", arguments: { taskId: "x" } },
          { agentId: "${a1}", inExecutionThread: true, requesterIds: [] },
        ],
      },
      {
        op: "tool",
        args: [
          { tool: "other_tool", turnId: "turn-1", callId: "c4", arguments: {} },
          { agentId: "${a1}", inExecutionThread: false, requesterIds: [] },
        ],
      },
    ],
  },
  {
    name: "waits",
    agents: [
      { save: "a1", name: "Ada" },
      { save: "a2", name: "Bob" },
    ],
    steps: [
      { op: "waits.list", args: ["${a1}"] },
      {
        op: "waits.insert",
        args: [
          {
            waitId: "w1",
            agentId: "${a1}",
            request: "d1",
            text: "Tell me when it rains",
            note: "Rain check",
            routineId: null,
            createdAt: "2025-12-06T05:46:40.000Z",
          },
        ],
      },
      {
        op: "waits.insert",
        args: [
          {
            waitId: "w2",
            agentId: "${a1}",
            request: "d2",
            text: "Ping me",
            note: "Ping",
            routineId: null,
            createdAt: "2025-12-06T05:46:41.000Z",
          },
        ],
      },
      {
        op: "waits.insert",
        args: [
          {
            waitId: "w3",
            agentId: "${a2}",
            request: "d3",
            text: "Later",
            note: "Later",
            routineId: null,
            createdAt: "2025-12-06T05:46:39.000Z",
          },
        ],
      },
      { op: "waits.list", args: ["${a1}"] },
      { op: "waits.hasOpenWait", args: ["${a1}", ["d2"]] },
      { op: "waits.hasOpenWait", args: ["${a1}", ["d9"]] },
      { op: "waits.hasOpenWait", args: ["${a2}", ["d1"]] },
      { op: "waits.markWoken", args: ["${a1}", ["w1"], "wake-1"] },
      { op: "waits.hasOpenWait", args: ["${a1}", ["wake-1"]] },
      { op: "waits.wokenBy", args: ["wake-1"] },
      { op: "waits.countByAgent" },
      { op: "waits.sideThreadOfWait", args: ["${a1}", "w2"] },
      { op: "waits.cancel", args: ["${a1}", "w2"] },
      { op: "waits.cancel", args: ["${a1}", "w2"] },
      { op: "waits.cancel", args: ["${a2}", "w1"] },
      {
        op: "waits.tool",
        args: [
          { tool: "list_waits", turnId: "turn-1", callId: "c1" },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "list_waits", turnId: "turn-1", callId: "c1", arguments: { agentId: "${a2}" } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "list_waits", turnId: "turn-1", callId: "c1", arguments: { agentId: "nobody" } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "await_event", turnId: "turn-1", callId: "c2", arguments: { note: "Wait for rain" } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "await_event", turnId: "turn-1", callId: "c2", arguments: { note: " " } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "await_event", turnId: "turn-1", callId: "c2", arguments: { note: "x" } },
          { agentId: "${a1}", inExecutionThread: true },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "close_wait", turnId: "turn-1", callId: "c3", arguments: { waitId: "w1" } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "close_wait", turnId: "turn-1", callId: "c3", arguments: { waitId: "w1" } },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "close_wait", turnId: "turn-1", callId: "c3", arguments: {} },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      {
        op: "waits.tool",
        args: [
          { tool: "other", turnId: "turn-1", callId: "c4", arguments: {} },
          { agentId: "${a1}", inExecutionThread: false },
        ],
      },
      { op: "waits.list", args: ["${a1}"] },
    ],
  },
  {
    name: "pins",
    agents: [
      { save: "a1", name: "Ada" },
      { save: "a2", name: "Bob" },
    ],
    steps: [
      { op: "pins.list", args: ["${a1}"] },
      { op: "pins.list", args: ["nobody"] },
      { op: "ensureThread", args: ["${a1}"] },
      {
        op: "seed",
        args: [
          "${a1}",
          null,
          [
            msg("m1", "user", "  Remember the code word  ", { senderMember: { id: "p1", name: "N".repeat(120) } }),
            msg("m2", "assistant", "  ", {
              attachments: [
                {
                  id: "f1",
                  name: "plan.pdf",
                  size: 1,
                  kind: "file",
                  mimeType: "application/pdf",
                  previewKind: "pdf",
                  previewUrl: null,
                },
                {
                  id: "f2",
                  name: "map.png",
                  size: 1,
                  kind: "image",
                  mimeType: "image/png",
                  previewKind: "image",
                  previewUrl: null,
                },
              ],
            }),
            msg("m3", "system", "System note"),
            msg("m4", "assistant", "Streaming", { status: "streaming" }),
            msg("m5", "user", "From an agent", { senderAgentId: "${a2}" }),
          ],
        ],
      },
      { op: "create", args: ["${a1}", "Side", "user"], save: "t1" },
      { op: "seed", args: ["${a1}", "${t1}", [msg("s1", "user", "Side note about the code word")]] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m1", pinned: true }] },
      { op: "advance", args: [1000] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m2", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m3", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m4", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "nope", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m1", pinned: true }] },
      { op: "advance", args: [1000] },
      { op: "pins.set", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "s1", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", taskId: "missing", messageId: "s1", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a2}", messageId: "m1", pinned: true }] },
      { op: "pins.setByAgent", args: ["${a1}", "${main:a1}", "m1", false] },
      { op: "pins.setByAgent", args: ["${a1}", "${main:a1}", "m5", true] },
      { op: "pins.setByAgent", args: ["${a1}", "other-thread", "m5", true] },
      { op: "pins.findByQuote", args: ["${a1}", "${thread:t1}", "CODE WORD", [], true] },
      { op: "pins.findByQuote", args: ["${a1}", "${main:a1}", "code word", ["m1"], true] },
      { op: "pins.findByQuote", args: ["${a1}", "${main:a1}", "code word", [], false] },
      { op: "pins.findByQuote", args: ["${a1}", "elsewhere", "code word", [], true] },
      { op: "pins.list", args: ["${a1}"] },
      { op: "rename", args: ["${a1}", "${t1}", "Side thread with a new name"] },
      { op: "restart" },
      { op: "pins.list", args: ["${a1}"] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m1", pinned: false }] },
      { op: "pins.set", args: [{ agentId: "${a1}", messageId: "m1", pinned: false }] },
      { op: "delete", args: ["${a1}", "${t1}"] },
      { op: "restart" },
      { op: "pins.list", args: ["${a1}"] },
    ],
  },
  {
    name: "pin-limit",
    agents: [{ save: "a1", name: "Ada" }],
    steps: [
      { op: "create", args: ["${a1}", "Many", "user"], save: "t1" },
      {
        op: "seed",
        args: [
          "${a1}",
          "${t1}",
          Array.from({ length: 52 }, (_, i) => msg(`p${i + 1}`, i % 2 ? "assistant" : "user", `Line ${i + 1}`)),
        ],
      },
      { op: "pins.setMany", args: ["${a1}", "${t1}", "p", 50] },
      { op: "pins.set", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "p51", pinned: true }] },
      { op: "pins.setByAgent", args: ["${a1}", "${thread:t1}", "p52", true] },
      { op: "pins.set", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "p50", pinned: true }] },
      { op: "pins.set", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "p1", pinned: false }] },
      { op: "pins.setByAgent", args: ["${a1}", "${thread:t1}", "p2", false] },
      { op: "pins.setByAgent", args: ["${a1}", "${thread:t1}", "p52", true] },
      { op: "pins.list", args: ["${a1}"] },
    ],
  },
  {
    name: "races",
    agents: [{ save: "a1", name: "Ada", update: { taskLimit: 2 } }],
    steps: [
      { op: "create", args: ["${a1}", "One", "user"], save: "t1" },
      { op: "create", args: ["${a1}", "Two", "user"], save: "t2" },
      {
        op: "parallel",
        args: [
          [
            { op: "rename", args: ["${a1}", "${t1}", "First name"] },
            { op: "close", args: ["${a1}", "${t1}"] },
            { op: "rename", args: ["${a1}", "${t1}", "Second name"] },
            { op: "reopen", args: ["${a1}", "${t1}"] },
            { op: "delete", args: ["${a1}", "${t2}"] },
            { op: "close", args: ["${a1}", "${t2}"] },
            { op: "list", args: ["${a1}"] },
          ],
        ],
      },
      { op: "list", args: ["${a1}"] },
      { op: "branch", args: [{ agentId: "${a1}", taskId: "${t1}", messageId: "x", requestId: "r1" }] },
      {
        op: "parallel",
        args: [
          [
            { op: "routineThread", args: ["${a1}", "routine-1", "Digest"] },
            { op: "routineThread", args: ["${a1}", "routine-1", "Digest"] },
            { op: "failed", args: ["${t1}", "late"] },
          ],
        ],
      },
      { op: "list", args: ["${a1}"] },
    ],
  },
];

const results: any[] = [];
for (const scenario of scenarios) results.push(await runScenario(scenario));
writeFileSync(join(out, "agent-tasks.json"), `${JSON.stringify({ start: START, scenarios: results }, null, 1)}\n`);
console.log(`wrote ${results.length} scenarios`);
process.exit(0);

async function runScenario(scenario: Scenario) {
  fakeIds = false;
  uuids = 0;
  now = START;
  timers = [];
  const folder = mkdtempSync(join(tmpdir(), "codebot-tasks-"));
  const userData = join(folder, "userData");
  const home = join(folder, "home");
  mkdirSync(userData, { recursive: true });
  mkdirSync(home, { recursive: true });
  const vars: Record<string, string> = {};
  let events: unknown[] = [];
  const pending = new Map<string, Promise<unknown>>();

  let db: any;
  let store: any;
  let conversation: any;
  let threads: any;
  let tasks: any;
  let waits: any;
  let pins: any;
  let mailbox: any;
  const emit = (event: any) => {
    // `#emit`: the channels and messaging stages take nothing here; then `tasks.event`.
    if (tasks?.event(event)) return;
    events.push(clone(event));
  };
  const scope = Effect.runSync(Scope.make());
  const open = async () => {
    db = new CodeBotDatabase(userData);
    store = new AgentStore(userData, home, db);
    await runCauseEffect(store.initialize());
    const shared = join(folder, "shared");
    mkdirSync(shared, { recursive: true });
    const mailboxStore = new MailboxStore(userData, shared, db);
    await Effect.runPromise(mailboxStore.initialize() as any);
    mailbox = realMailbox(mailboxStore);
    conversation = new ConversationRuntime(store, emit, () => store.list());
    threads = new AgentThreadStore(db);
    tasks = new AgentTasks({
      store: threads,
      mailbox,
      conversation,
      hooks: {
        emit,
        agent: (agentId: string) => store.get(agentId),
        defaultTaskLimit: () => AGENT_TASK_LIMIT_DEFAULT,
        hold: () => null,
        queued: () => {},
        turnActive: (agentId: string, threadId: string) => db.readActiveTurnId(agentId, threadId) !== null,
        archived: () => Effect.void,
        turnAnswer: () => null,
        closeTask: (agentId: string, taskId: string) => closeTask({ agentId, taskId }),
        fork: (work: any) => {
          Effect.runFork(work.pipe(Effect.forkIn(scope, { startImmediately: true })));
        },
      },
    });
    waits = new AgentWaits({
      store: new AgentWaitStore({ database: db }),
      mailbox,
      hooks: {
        emit,
        ownsRoutine: () => false,
        hasRoutine: () => false,
        requireKnownAgent: (agentId: string) => conversation.requireKnownAgent(agentId),
        isSideThread: (agentId: string, taskId: string) => tasks.isSideThread(agentId, taskId),
      },
    });
    pins = new MessagePins({
      store,
      tasks,
      changed: (agentId: string) => emit({ type: "message-pins-changed", agentId }),
    });
  };
  await open();
  for (const agent of scenario.agents) {
    const created = await runCauseEffect(
      store.createAgent({ name: agent.name, description: "", avatarSeed: "seed-1", avatarHue: null }),
    );
    vars[agent.save] = created.id;
    if (agent.update) await runCauseEffect(store.updateAgent({ agentId: created.id, ...agent.update }));
  }
  fakeIds = true;

  // ---- the glue of AgentService (agent-service.ts), with the stand-ins of the Rust host ----
  const lifecycle = <A>(run: () => A) => Effect.try({ try: run, catch: (cause) => ({ cause }) });
  const stopTask = (input: any, byUser: boolean) =>
    Effect.gen(function* () {
      const task = yield* lifecycle(() => tasks.require(input.agentId, input.taskId));
      const turnId = conversation.loadedExecutionSnapshot(task.threadId)?.activeTurnId;
      if (turnId) {
        tasks.markStopped(task.taskId, turnId, byUser);
        return yield* Effect.fail({ cause: NOT_READY() });
      } else if (byUser) yield* tasks.releaseAfterLostWork(task.taskId);
      tasks.changed(task.agentId);
    });
  function closeTask(input: any) {
    return Effect.gen(function* () {
      const running = yield* lifecycle(() => {
        const found = tasks.require(input.agentId, input.taskId);
        return conversation.loadedExecutionSnapshot(found.threadId)?.activeTurnId ? tasks.turnEnd(found.taskId) : null;
      });
      yield* stopTask(input, false);
      if (running) yield* running.pipe(Effect.timeoutOption(15_000));
      const task = yield* lifecycle(() => tasks.require(input.agentId, input.taskId));
      tasks.close(task);
      yield* tasks.releaseHeldRequests(task);
    });
  }
  const deleteTask = (input: any) =>
    Effect.gen(function* () {
      const { task, wasOpen } = yield* lifecycle(() => {
        const found = tasks.require(input.agentId, input.taskId);
        if (conversation.loadedExecutionSnapshot(found.threadId)?.activeTurnId)
          throw new Error(sourceText("error.backend.threadStillRunning"));
        const wasOpen = found.closedAt === null;
        if (wasOpen) tasks.close(found);
        return { task: found, wasOpen };
      });
      void wasOpen;
      yield* tasks.releaseHeldRequests(task);
      conversation.forgetExecutionThread(task.threadId);
      yield* lifecycle(() => tasks.delete(task));
      pins.messagesDeleted(task.agentId);
    });
  const readTaskPage = (input: any) => {
    const { threadId } = tasks.require(input.agentId, input.taskId);
    const none = (hasOlder: boolean) => ({
      conversation: { agentId: input.agentId, threadId, activeTurnId: null, revision: 0, messages: [] },
      hasOlder,
    });
    if (input.limit === 0) return none(db.conversationCountBefore(threadId, input.beforeMessageId, {}) > 0);
    const cursor = db.conversationCursorAt(threadId, input.beforeMessageId);
    if (!cursor) return none(false);
    const page = db.readConversationPage(input.agentId, threadId, { type: "before", cursor }, input.limit, {});
    return {
      conversation: {
        agentId: input.agentId,
        threadId,
        activeTurnId: page.activeTurnId,
        revision: page.revision,
        messages: page.messages,
      },
      hasOlder: page.pageInfo.hasOlder,
    };
  };
  const readTaskAround = (input: any) => {
    const { threadId } = tasks.require(input.agentId, input.taskId);
    const page = db.readConversationPage(
      input.agentId,
      threadId,
      { type: "around", messageId: input.messageId },
      input.limit,
      {},
    );
    const last = page.messages.at(-1);
    return {
      conversation: {
        agentId: input.agentId,
        threadId,
        activeTurnId: page.activeTurnId,
        revision: page.revision,
        messages: page.messages,
      },
      hasOlder: page.pageInfo.hasOlder,
      hasNewer: last ? db.conversationHasAfter(threadId, last.id, {}) : false,
    };
  };
  const record = (task: any) => (task ? clone(task) : null);

  const expand = (value: any): any => {
    if (typeof value === "string") {
      return value.replace(/\$\{([a-z]+:)?([a-zA-Z0-9]+)\}/g, (_match, kind: string | undefined, name: string) => {
        if (!kind) return vars[name] ?? `\${${name}}`;
        if (kind === "thread:") return threads.task(vars[name])?.threadId ?? "missing-thread";
        if (kind === "updated:") return threads.task(vars[name])?.updatedAt ?? "";
        if (kind === "main:") return store.get(vars[name])?.threadId ?? "";
        return "";
      });
    }
    if (Array.isArray(value)) return value.map(expand);
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, expand(v)]));
    return value;
  };

  // The harness steps (TS code that the Rust side does its own way) take real ids, so that the ids of the ported code
  // (t1, t2, ...) count the same on both sides.
  const run = async (op: string, args: any[], key?: string): Promise<unknown> => {
    if (!HARNESS_OPS.has(op) || !fakeIds) return runPorted(op, args, key);
    fakeIds = false;
    try {
      return await runPorted(op, args, key);
    } finally {
      fakeIds = true;
    }
  };
  const runPorted = async (op: string, args: any[], key?: string): Promise<unknown> => {
    switch (op) {
      case "list":
        return tasks.snapshot(args[0]);
      case "limit":
        return tasks.limit(args[0]);
      case "oneTurnAtATime":
        return tasks.oneTurnAtATime(args[0]);
      case "openTaskIds":
        return tasks.openTaskIds(args[0]);
      case "threadId":
        return tasks.threadId(args[0]);
      case "taskForThread":
        return tasks.taskForThread(args[0]);
      case "isSideThread":
        return tasks.isSideThread(args[0], args[1]);
      case "isPersonThread":
        return tasks.isPersonThread(args[0], args[1]);
      case "isBranchThread":
        return tasks.isBranchThread(args[0]);
      case "isRoutineThreadId":
        return tasks.isRoutineThreadId(args[0]);
      case "taskReport":
        return tasks.taskReport(args[0]);
      case "create":
        return record(tasks.create(args[0], args[1], args[2]));
      case "changed":
        tasks.changed(args[0]);
        return null;
      case "read":
        return tasks.read(args[0], args[1]);
      case "rename":
        tasks.rename(tasks.require(args[0], args[1]), args[2]);
        return null;
      case "reopen":
        tasks.reopen(tasks.require(args[0], args[1]));
        return null;
      case "close":
        await runCauseEffect(closeTask({ agentId: args[0], taskId: args[1] }));
        return null;
      case "delete":
        await runCauseEffect(deleteTask({ agentId: args[0], taskId: args[1] }));
        return null;
      case "archived":
        return tasks.archivedPage(args[0], args[1]);
      case "failed":
        tasks.failed(args[0], args[1]);
        return null;
      case "routineThread":
        return record(tasks.routineThread(args[0], args[1], args[2]));
      case "waitThread":
        return record(tasks.waitThread(args[0], args[1]));
      case "ensureThread":
        store.ensureThreadIdNow(args[0]);
        return null;
      case "seed": {
        const threadId = args[1] ? threads.task(args[1]).threadId : store.get(args[0]).threadId;
        db.persistConversationChanges({
          agentId: args[0],
          threadId,
          activeTurnId: null,
          changedMessages: args[2],
          eventType: "test.seed",
        });
        return null;
      }
      case "readPage":
        return readTaskPage(args[0]);
      case "readAround":
        return readTaskAround(args[0]);
      case "branch": {
        const result = await Effect.runPromise(Effect.result(tasks.branch(args[0])));
        if (result._tag === "Failure") {
          const failure: any = result.failure;
          return { failed: failure.reason, error: errorOf(failure.cause) };
        }
        tasks.changed(result.success.agentId);
        return { record: record(result.success), task: tasks.publicTask(result.success) };
      }
      case "event":
        emit(args[0]);
        return null;
      case "setActiveTurn": {
        const task = tasks.require(args[0], args[1]);
        conversation.registerTaskThread(args[0], task.threadId);
        conversation.ensureSnapshot(args[0], task.threadId);
        const live = conversation.loadedExecutionSnapshot(task.threadId);
        live.activeTurnId = args[2];
        return null;
      }
      case "awaitTurnEnd": {
        const ended = tasks.turnEnd(args[0]).pipe(Effect.timeoutOption(args[1]), Effect.map(Option.isSome));
        pending.set(key!, Effect.runPromise(ended));
        return null;
      }
      case "await":
        return await pending.get(args[0]);
      case "advance": {
        const target = now + args[0];
        for (;;) {
          const due = timers
            .filter((t) => !t.cleared && t.due <= target)
            .sort((a, b) => a.due - b.due || a.seq - b.seq)[0];
          if (!due) break;
          due.cleared = true;
          now = Math.max(now, due.due);
          due.fn();
          await flush();
        }
        now = target;
        await flush();
        return null;
      }
      case "tool":
        return (await Effect.runPromise(tasks.handleTool(args[0], args[1]))) ?? null;
      case "waits.list":
        return waits.list(args[0]);
      case "waits.insert": {
        const w = args[0];
        db.connection
          .prepare(
            "INSERT INTO agent_waits (wait_id, agent_id, request_delivery_id, request_text, note, routine_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
          )
          .run(w.waitId, w.agentId, w.request, w.text, w.note, w.routineId, w.createdAt);
        return null;
      }
      case "waits.hasOpenWait": {
        const [agentId, deliveryIds] = args;
        return waits
          .list(agentId)
          .waits.some(
            (wait: any) =>
              deliveryIds.includes(wait.requestMessageId) ||
              (wait.wakeDeliveryId !== null && deliveryIds.includes(wait.wakeDeliveryId)),
          );
      }
      case "waits.markWoken":
        waits.markWoken(args[0], args[1], args[2]);
        return null;
      case "waits.wokenBy":
        return waits.wokenBy(args[0]);
      case "waits.countByAgent":
        return [...waits.countByAgent()];
      case "waits.sideThreadOfWait":
        return waits.sideThreadOfWait(args[0], args[1]);
      case "waits.cancel":
        waits.cancel(args[0], args[1]);
        return null;
      case "waits.tool":
        return waits.handleTool(args[0], args[1]) ?? null;
      case "pins.list":
        return pins.list(args[0]);
      case "pins.set":
        return await runMessagePin(
          pins
            .set(args[0], { kind: "person", sender: null })
            .pipe(
              Effect.mapError((failure: any) =>
                failure?._tag === "MessagePinRefused" ? failure : { cause: failure.cause },
              ),
            ),
        );
      case "pins.setMany": {
        const [agentId, taskId, prefix, count] = args;
        let last: any = null;
        for (let i = 1; i <= count; i++) {
          now += 1000;
          last = await runMessagePin(
            pins.set({ agentId, taskId, messageId: `${prefix}${i}`, pinned: true }, { kind: "person", sender: null }),
          );
        }
        return { count: last.pins.length, first: last.pins[0], last: last.pins.at(-1) };
      }
      case "pins.setByAgent":
        return await runCauseEffect(
          pins.setByAgent({ agentId: args[0], threadId: args[1], messageId: args[2], pinned: args[3] }),
        );
      case "pins.findByQuote":
        return pins.findByQuote(args[0], args[1], args[2], { exclude: new Set(args[3]), pinned: args[4] });
      case "restart":
        db.close();
        await open();
        return null;
      case "parallel": {
        const settled = await Promise.all(
          (args[0] as Step[]).map(async (step) => {
            try {
              return { op: step.op, result: clone(await run(step.op, expand(step.args ?? []), step.key)) };
            } catch (error) {
              return { op: step.op, error: errorOf(error) };
            }
          }),
        );
        return settled;
      }
      default:
        throw new Error(`unknown op ${op}`);
    }
  };

  const steps: any[] = [];
  for (const step of scenario.steps) {
    events = [];
    const args = expand(step.args ?? []);
    const entry: any = { op: step.op, args: step.args ?? [] };
    if (step.key) entry.key = step.key;
    if (step.save) entry.save = step.save;
    if (process.env.TRACE) console.error(scenario.name, step.op, JSON.stringify(step.args ?? []).slice(0, 120));
    try {
      const result = await run(step.op, args, step.key);
      await flush();
      entry.result = clone(result);
      if (step.save) {
        const saved: any = result;
        vars[step.save] = saved?.taskId ?? saved?.record?.taskId ?? saved?.id ?? "";
      }
    } catch (error) {
      await flush();
      entry.error = errorOf(error);
    }
    entry.events = clone(events);
    steps.push(entry);
  }
  db.close();
  rmSync(folder, { recursive: true, force: true });
  return { name: scenario.name, agents: scenario.agents, steps };
}

function errorOf(error: any) {
  return { message: String(error?.message ?? error), reference: errorReference(error) };
}
