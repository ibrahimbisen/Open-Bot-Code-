// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/queue-controls.json from the REAL QueueControls (cancel, edit, update, reorder, the hold-wake
// timer) with logging fakes for the mailbox, mailbox sync, conversation, drain and hooks. The hold timer is a fake
// clock: setTimeout with the hold delay is captured while an operation runs, and an "advance" operation fires it.
// Run from the repo root:  bun crates/runtime/tools/record-queue-controls.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Result } from "effect";
import { QueueControls } from "../../../src/backend/agent/queue-controls";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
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
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));

const HOLD_WAKE_MS = 10 * 60_000 + 1_000;
const AGENTS = ["a1", "a2", "a3"];
const ACTIONS = ["begin", "cancel", "retain-attachments", "save"] as const;

// Fake clock for the hold timer.
let now = 0;
let seq = 0;
let timers: { seq: number; due: number; callback: () => void; cleared: boolean }[] = [];
let capture = false;
let timerLog: any[] = [];
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
(globalThis as any).setTimeout = (callback: () => void, ms?: number, ...rest: any[]) => {
  if (!capture || ms !== HOLD_WAKE_MS) return (realSetTimeout as any)(callback, ms, ...rest);
  const timer = { seq: ++seq, due: now + ms, callback, cleared: false };
  timers.push(timer);
  timerLog.push({ k: "setTimeout", ms });
  return Object.assign(timer, { unref() { return timer; } });
};
(globalThis as any).clearTimeout = (timer: any) => {
  if (timer && typeof timer === "object" && "seq" in timer) {
    timer.cleared = true;
    timerLog.push({ k: "clearTimeout" });
    return;
  }
  return (realClearTimeout as any)(timer);
};

const scenarios: any[] = [];
for (let seed = 1; seed <= 60; seed++) {
  const r = rng(seed * 313);
  let log: any[] = [];
  const record = (entry: any) => log.push(clone(entry));
  now = 0;
  timers = [];
  const cfg = {
    channel: new Set<string>(),
    deliveries: new Map<string, any>(),
    finished: null as string | null,
    matches: true,
    failAt: new Set<string>(),
    lane: [] as string[],
    queued: [] as string[],
    exec: [] as string[],
    hasSnapshot: true,
  };
  const failing = (kind: string, ret: any) => {
    record({ k: kind, ...ret, ret: cfg.failAt.has(kind) ? "fail" : "ok" });
    return cfg.failAt.has(kind) ? Effect.fail({ cause: new Error(`${kind} failed`) }) : Effect.void;
  };
  const mailbox: any = {
    getDelivery: (id: string) => {
      const ret = cfg.deliveries.get(id) ?? null;
      record({ k: "getDelivery", id, ret });
      return ret ?? undefined;
    },
    cancel: (agentId: string, deliveryId: string) => failing("cancel", { agentId, deliveryId }),
    finishedQueueEditAction: (agentId: string, deliveryId: string, editId: string) => {
      record({ k: "finishedAction", agentId, deliveryId, editId, ret: cfg.finished });
      return cfg.finished ?? undefined;
    },
    discardDraft: (id: string) => failing("discardDraft", { id }),
    matchesFinishedQueueSave: (agentId: string, deliveryId: string, editId: string, text: string, keep: string[], drafts: string[]) => {
      record({ k: "matchesFinishedSave", agentId, deliveryId, editId, text, keep, drafts, ret: cfg.matches });
      return cfg.matches;
    },
    beginQueueEdit: (agentId: string, deliveryId: string, editId: string) => {
      record({ k: "beginEdit", agentId, deliveryId, editId, ret: cfg.failAt.has("beginEdit") ? "fail" : "ok" });
      if (cfg.failAt.has("beginEdit")) throw new Error("beginEdit failed");
    },
    retainQueueEditAttachments: (agentId: string, deliveryId: string, editId: string, drafts: string[]) => {
      record({ k: "retain", agentId, deliveryId, editId, drafts, ret: cfg.failAt.has("retain") ? "fail" : "ok" });
      if (cfg.failAt.has("retain")) throw new Error("retain failed");
    },
    updateQueuedMessage: (agentId: string, deliveryId: string, text: string, keep: string[], drafts: string[], editId: string | undefined, sender: any) =>
      failing("updateQueued", { agentId, deliveryId, text, keep, drafts, editId: editId ?? null, sender: sender ?? null }),
    finishQueueEdit: (agentId: string, deliveryId: string, editId: string) => {
      record({ k: "finishEdit", agentId, deliveryId, editId, ret: cfg.failAt.has("finishEdit") ? "fail" : "ok" });
      if (cfg.failAt.has("finishEdit")) throw new Error("finishEdit failed");
    },
    listQueue: (agentId: string) => {
      const ret = { agentId, deliveries: [{ id: "q1", status: "queued" }] };
      record({ k: "listQueue", agentId, ret });
      return ret;
    },
    laneQueuedIds: (agentId: string, taskId: string | null) => {
      record({ k: "lane", agentId, taskId, ret: cfg.lane });
      return cfg.lane;
    },
    queuedDeliveryIds: (agentId: string) => {
      record({ k: "queuedIds", agentId, ret: cfg.queued });
      return cfg.queued;
    },
    queuedExecutionDeliveryIds: (agentId: string) => {
      record({ k: "queuedExecIds", agentId, ret: cfg.exec });
      return cfg.exec;
    },
    reorderQueue: (agentId: string, order: string[]) => failing("reorderQueue", { agentId, order }),
  };
  const mailboxSync: any = {
    emitQueue: (agentId: string) => record({ k: "emitQueue", agentId }),
    queueSnapshot: (agentId: string) => {
      const ret = { agentId, deliveries: [], hold: null };
      record({ k: "queueSnapshot", agentId, ret });
      return ret;
    },
    syncMailboxMessages: (snapshot: any) => record({ k: "syncMailbox", agentId: snapshot.agentId }),
  };
  const conversation: any = {
    snapshotToUpdate: (agentId: string) => {
      record({ k: "snapshotToUpdate", agentId, ret: cfg.hasSnapshot });
      return cfg.hasSnapshot ? { agentId } : undefined;
    },
    emitConversation: (snapshot: any, eventType?: string) => record({ k: "emitConversation", agentId: snapshot.agentId, eventType: eventType ?? null }),
  };
  const drain: any = { scheduleDrain: (agentId: string) => record({ k: "scheduleDrain", agentId }) };
  const hooks: any = {
    channelAssignment: (deliveryId: string) => {
      const ret = cfg.channel.has(deliveryId);
      record({ k: "channelAssignment", deliveryId, ret });
      return ret ? { channelId: "c1" } : null;
    },
  };
  const controls = new QueueControls({ store: {}, mailbox, mailboxSync, conversation, providers: {}, endpoints: {}, drain, routines: {}, hooks } as never);

  const ids = ["d1", "d2", "d3", "d4", "d5", "d6"];
  const someIds = () => ids.filter(() => r() < 0.5);
  const ops: any[] = [];
  const count = 5 + Math.floor(r() * 8);
  for (let i = 0; i < count; i++) {
    const kind = pick(r, ["cancel", "edit", "edit", "edit", "update", "reorder", "reorder", "advance", "dispose"] as const);
    const agentId = pick(r, AGENTS);
    // The world for this operation.
    cfg.channel = new Set(ids.filter(() => r() < 0.1));
    cfg.deliveries = new Map(
      ids.map((id) => [id, { delivery: { id, recipientAgentId: agentId, status: "queued", sender: pick(r, [{ kind: "user" }, { kind: "agent", agentId: pick(r, AGENTS) }, { kind: "routine" }]), ...(r() < 0.5 ? { editing: pick(r, [true, { editId: "e1" }, false, null]) } : {}) } }]),
    );
    cfg.finished = r() < 0.35 ? pick(r, ["begin", "save", "cancel", "retain-attachments"]) : null;
    cfg.matches = r() < 0.6;
    cfg.failAt = new Set(["cancel", "discardDraft", "beginEdit", "retain", "updateQueued", "finishEdit", "reorderQueue"].filter(() => r() < 0.08));
    cfg.lane = ids.filter(() => r() < 0.6);
    cfg.queued = [...ids.filter(() => r() < 0.7)].sort(() => r() - 0.5);
    cfg.exec = ["x1", "x2"].filter(() => r() < 0.5);
    cfg.hasSnapshot = r() < 0.7;
    log = [];
    timerLog = [];
    let input: any = null;
    let sender: any = null;
    let result: any;
    let failure: any = null;
    const deliveryId = pick(r, ids);
    const run = (effect: any) => {
      capture = true;
      try {
        const outcome = Effect.runSync(Effect.result(effect) as any) as any;
        if (Result.isFailure(outcome)) {
          const cause = (outcome as any).failure.cause;
          failure = { rejected: cause?.constructor?.name === "QueueEditRejectedError", message: String(cause?.message ?? cause) };
        } else result = (outcome as any).success ?? null;
      } finally {
        capture = false;
      }
    };
    if (kind === "cancel") {
      input = { agentId, deliveryId };
      run(controls.cancel(agentId, deliveryId));
    } else if (kind === "edit") {
      const action = pick(r, ACTIONS);
      const drafts = someIds().slice(0, 2).map((d) => `draft-${d}`);
      input =
        action === "begin" || action === "cancel"
          ? { action, deliveryId, editId: "e1" }
          : action === "retain-attachments"
            ? { action, deliveryId, editId: "e1", attachmentDraftIds: drafts }
            : { action, deliveryId, editId: "e1", text: pick(r, ["new text", "", "x".repeat(5)]), keepAttachmentIds: someIds().slice(0, 2).map((d) => `att-${d}`), attachmentDraftIds: drafts };
      sender = r() < 0.4 ? { kind: "user" } : null;
      run(controls.edit(agentId, input, sender ?? undefined));
    } else if (kind === "update") {
      input = { agentId, deliveryId, text: "updated", keepAttachmentIds: someIds().slice(0, 2), attachmentDraftIds: someIds().slice(0, 2) };
      sender = r() < 0.4 ? { kind: "agent", agentId: "a2" } : null;
      run(controls.update(input, sender ?? undefined));
    } else if (kind === "reorder") {
      const moved = someIds().sort(() => r() - 0.5);
      input = { agentId, deliveryIds: moved, ...(r() < 0.6 ? { taskId: pick(r, ["task-1", null]) } : {}) };
      if (r() < 0.4 && cfg.lane.length) {
        // A valid move: a subset of the lane, the rest of the lane being edited.
        const set = cfg.lane.filter(() => r() < 0.6);
        input.deliveryIds = set;
        for (const id of cfg.lane) if (!set.includes(id)) cfg.deliveries.set(id, { delivery: { id, editing: true } });
        for (const id of set) cfg.channel.delete(id);
        input.taskId = input.taskId ?? "task-1";
      }
      run(controls.reorder(input));
    } else if (kind === "advance") {
      const to = now + pick(r, [1_000, 300_000, 601_000, 700_000, 1_300_000]);
      input = { to };
      now = to;
      for (const timer of [...timers].filter((t) => !t.cleared && t.due <= now).sort((a, b) => a.due - b.due || a.seq - b.seq)) {
        timer.cleared = true;
        timer.callback();
      }
    } else {
      input = {};
      controls.dispose();
    }
    ops.push({ kind, agentId, input, sender, log: clone(log), timerLog: clone(timerLog), failure, result: clone(result), pending: timers.filter((t) => !t.cleared).length });
  }
  scenarios.push({ ops });
}

writeFileSync(join(out, "queue-controls.json"), `${JSON.stringify({ scenarios })}\n`);
console.log("queue-controls:", scenarios.length, "scenarios", scenarios.reduce((n, s) => n + s.ops.length, 0), "ops");
