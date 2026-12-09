// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/mailbox-sync.json from the REAL MailboxSync with logging fakes for the mailbox, the database,
// the conversation runtime, the routine scheduler and the hooks. Each scenario is a sequence of operations on one
// MailboxSync; each operation records the snapshot before, the call log, the snapshot after and the return value.
// Run from the repo root:  bun crates/runtime/tools/record-mailbox-sync.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Scope } from "effect";
import { MailboxSync } from "../../../src/backend/agent/mailbox-sync";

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

const AGENTS = ["a1", "a2", "a3"];
const STATUSES = ["queued", "starting", "running", "completed", "failed", "cancelled"];
const stamp = (n: number) => new Date(Date.UTC(2026, 0, 1, 0, 0, 0) + n * 60_000).toISOString();

function teammateText(sender: string, messageId: string, body: string) {
  return `Message from CodeBot teammate Name (${sender}).\nMessage ID: ${messageId}\nThe sender wants an answer.\n--- collaborator message ---\n${body}`;
}

let calm = false;
const scenarios: any[] = [];
for (let seed = 1; seed <= 40; seed++) {
  const r = rng(seed * 101);
  let clock = 0;
  const nextTime = () => stamp(clock++);
  let log: any[] = [];
  const record = (entry: any) => log.push(clone(entry));

  // The world the fakes answer from.
  const deliveries = new Map<string, any>();
  const makeDelivery = (id: string, recipient: string) => {
    const starting = r() < 0.3;
    const d: any = { id, recipientAgentId: recipient, status: starting ? "starting" : pick(r, STATUSES), position: pick(r, [0, 1, 2, null]), turnId: starting ? null : pick(r, [null, null, "t1", "t2"]), sender: { kind: "user" } };
    if (r() < 0.3) d.error = "boom";
    deliveries.set(id, { delivery: d, ...(r() < 0.2 ? { planContinuation: { turnIds: pick(r, [[], ["pt1"], ["pt1", "pt2"]]) } } : {}), ...(r() < 0.2 ? { resumeAfterUsageLimit: { previousTurnIds: pick(r, [[], ["rt1"]]) } } : {}) });
    return d;
  };
  for (let i = 1; i <= 8; i++) makeDelivery(`d${i}`, pick(r, AGENTS));
  const message = (id: string, extra: any = {}) => {
    const m: any = { id, author: pick(r, ["user", "assistant", "system"]), source: "user", text: pick(r, ["hi", "hello  ", "see @[x](agent:a2) and @[f](attachment:att1)", ""]), createdAt: nextTime(), status: "completed", ...extra };
    if (r() < 0.4) m.turnId = pick(r, ["t1", "t2", "d1", "d2"]);
    if (r() < 0.2) m.senderAgentId = pick(r, AGENTS);
    if (r() < 0.2) m.attachments = [{ id: "att1", name: "file.txt", mimeType: "text/plain", size: 3 }];
    return m;
  };
  const mailboxMessage = (i: number) => {
    const k = r();
    if (k < 0.3) return message(`mm${i}`, { author: "user", senderAgentId: pick(r, AGENTS), text: pick(r, ["hello", "hello", "hello\n", "other"]), exchange: { direction: "incoming", messageId: `in${i}`, expectsReply: true, deliveries: [] } });
    if (k < 0.6) {
      const ds = Array.from({ length: 1 + Math.floor(r() * 3) }, (_, j) => ({ id: `d${1 + Math.floor(r() * 8)}`, status: pick(r, STATUSES), position: pick(r, [0, 1, 2, null]), ...(r() < 0.3 ? { error: "old" } : {}) }));
      return message(`mm${i}`, { author: "assistant", exchange: { direction: "outgoing", ...(r() < 0.3 ? { expectsReply: false } : {}), deliveries: ds } });
    }
    return message(`mm${i}`, { author: pick(r, ["user", "assistant"]) });
  };
  const worldMessages = Array.from({ length: 6 }, (_, i) => mailboxMessage(i));
  const deleted = new Set(worldMessages.filter(() => r() < 0.15).map((m) => m.id));
  const executionThreads = new Set(r() < 0.15 ? ["th-exec"] : []);
  const published = new Set<string>(r() < 0.5 ? AGENTS : []);
  const worldSnapshots = new Map<string, any>(AGENTS.map((id) => [id, { agentId: id, threadId: `th-${id}`, activeTurnId: pick(r, [null, "t1"]), revision: 3, messages: [] as any[] }]));
  const failMark = r() < 0.4;

  const mailbox: any = {
    getDelivery: (id: string) => {
      const ret = deliveries.get(id) ?? null;
      record({ k: "getDelivery", id, ret });
      return ret ?? undefined;
    },
    conversationMessages: (agentId: string, options: any) => {
      const ret = clone(worldMessages.filter((m) => options.fromCreatedAt === undefined || m.createdAt >= options.fromCreatedAt));
      record({ k: "conversationMessages", agentId, fromCreatedAt: options.fromCreatedAt ?? null, ret });
      return ret;
    },
    reactionsFor: (agentId: string) => {
      const map = new Map<string, any[]>();
      for (const m of worldMessages) if (!calm && r() < 0.3) map.set(m.id, [{ actor: { kind: pick(r, ["user", "agent"]) }, emoji: pick(r, ["👍", "🎉"]) }, ...(r() < 0.3 ? [{ actor: { kind: "user" }, emoji: "❤" }] : [])]);
      record({ k: "reactionsFor", agentId, ret: Object.fromEntries(map) });
      return map;
    },
    outgoingRequestStatus: (delivery: any, expectsReply: boolean) => {
      const ret = calm ? "queued" : pick(r, ["queued", "running", "answered", "failed"]);
      record({ k: "outgoingRequestStatus", delivery, expectsReply, ret });
      return ret;
    },
    queuedPositions: () => {
      const map = new Map<string, number>();
      for (const id of deliveries.keys()) if (r() < 0.5) map.set(id, Math.floor(r() * 5));
      record({ k: "queuedPositions", ret: Object.fromEntries(map) });
      return map;
    },
    awaitedThreadRequests: () => {
      const ret = Array.from({ length: Math.floor(r() * 4) }, (_, i) => ({ deliveryId: `d${1 + Math.floor(r() * 8)}`, status: pick(r, ["queued", "running"]), senderAgentId: pick(r, AGENTS) }));
      record({ k: "awaitedThreadRequests", ret });
      return ret;
    },
    listQueue: (agentId: string) => {
      const list = [...deliveries.values()].map((c) => c.delivery).filter((d) => d.recipientAgentId === agentId);
      const ret = { agentId, deliveries: clone(list), ...(r() < 0.2 ? { hold: { reason: "old" } } : {}) };
      record({ k: "listQueue", agentId, ret });
      return ret;
    },
    taskRoutineDeliveries: (agentId: string) => {
      const ret = r() < 0.3 ? [{ id: `task-${agentId}`, status: "queued", recipientAgentId: agentId }] : [];
      record({ k: "taskRoutineDeliveries", agentId, ret });
      return ret;
    },
    senderAgentIdsForRecipient: (agentId: string) => {
      const ret = AGENTS.filter((id) => id !== agentId && r() < 0.5);
      record({ k: "senderAgentIdsForRecipient", agentId, ret });
      return ret;
    },
    markRunning: (deliveryId: string, turnId: string) => {
      record({ k: "markRunning", deliveryId, turnId, ret: failMark ? "fail" : "ok" });
      return failMark ? Effect.fail(new Error("mark failed")) : Effect.void;
    },
  };
  const database: any = {
    deletedConversationMessageIds: (threadId: string) => {
      const ret = new Set(deleted);
      record({ k: "deleted", threadId, ret: [...ret] });
      return ret;
    },
    readConversationPage: (agentId: string, threadId: string, cursor: any, limit: number) => {
      const messages = clone(worldMessages.slice(0, 3 + Math.floor(r() * 3))).map((m: any) => ({ ...m, ...(r() < 0.5 ? { text: `${m.text} older` } : {}) }));
      const ret = { agentId, threadId, activeTurnId: pick(r, [null, "t1"]), revision: 4, messages };
      record({ k: "readConversationPage", agentId, threadId, cursor, limit, ret });
      return ret;
    },
    changedConversationMessages: (threadId: string, messages: any[]) => {
      const ret = messages.filter(() => r() < 0.7);
      record({ k: "changedConversationMessages", threadId, messages, ret });
      return ret;
    },
    persistConversationChanges: (input: any) => {
      record({ k: "persist", input });
    },
  };
  const conversation: any = {
    isExecutionThread: (threadId: string | null) => {
      const ret = threadId !== null && executionThreads.has(threadId);
      record({ k: "isExecutionThread", threadId, ret });
      return ret;
    },
    snapshot: (agentId: string) => {
      const ret = r() < 0.7 ? worldSnapshots.get(agentId) : undefined;
      record({ k: "snapshot", agentId, ret: ret ?? null });
      return ret;
    },
    snapshotToUpdate: (agentId: string) => {
      const ret = r() < 0.8 ? worldSnapshots.get(agentId) : undefined;
      record({ k: "snapshotToUpdate", agentId, ret: ret ?? null });
      return ret;
    },
    emitConversation: (snapshot: any) => record({ k: "emitConversation", snapshot }),
    hasPublishedConversation: (agentId: string) => {
      const ret = published.has(agentId);
      record({ k: "hasPublished", agentId, ret });
      return ret;
    },
    publishConversation: (snapshot: any, signature: string) => {
      record({ k: "publishConversation", snapshot, signature: signature.length > 0 ? "<sig>" : "" });
    },
    snapshotWithTurn: (agentId: string, turnId: string) => {
      const ret = r() < 0.6;
      record({ k: "snapshotWithTurn", agentId, turnId, ret });
      return ret ? {} : undefined;
    },
  };
  const routines: any = {
    reconcileDelivery: (delivery: any) => {
      const ret = r() < 0.25;
      record({ k: "reconcileDelivery", delivery, ret });
      return ret;
    },
    stateChanged: (agentId: string) => record({ k: "stateChanged", agentId }),
  };
  const hooks: any = {
    emit: (event: any) => record({ k: "emit", event }),
    emitError: (code: string, error: any, agentId?: string) => record({ k: "emitError", code, error: String(error?.message ?? error), agentId: agentId ?? null }),
    queueHold: (agentId: string) => {
      const ret = r() < 0.5 ? { reason: "provider", until: null } : null;
      record({ k: "queueHold", agentId, ret });
      return ret;
    },
    threadRequestsChanged: (agentId: string) => record({ k: "threadRequestsChanged", agentId }),
  };
  const scope = Effect.runSync(Scope.make());
  const sync = new MailboxSync({ database, mailbox, conversation, routines, scope: () => scope, hooks } as never);

  const snapshotWith = (agentId: string) => {
    const messages = Array.from({ length: Math.floor(r() * 6) }, (_, i) => {
      const k = r();
      if (k < 0.2) return message(`own${i}`, { delivery: { id: `d${1 + Math.floor(r() * 8)}`, status: pick(r, STATUSES), position: pick(r, [0, 1, null]) } });
      if (k < 0.35) return clone(pick(r, worldMessages));
      if (k < 0.5) {
        const incoming = worldMessages.filter((m) => m.exchange?.direction === "incoming");
        const original = incoming.length ? pick(r, incoming) : undefined;
        const sender = original && r() < 0.8 ? original.senderAgentId : pick(r, AGENTS);
        return message(`copy${i}`, { author: "user", text: teammateText(sender, original ? original.exchange.messageId : "in99", original ? original.text : "hello") });
      }
      if (k < 0.6) return { ...mailboxMessage(i), id: `stale${i}` };
      if (k < 0.7) return message(`own${i}`, { author: "system", source: "system", itemType: pick(r, ["model-switch:usage-limit", "model-switch:provider-error", "other"]), turnId: pick(r, ["d1", "d2"]) });
      return message(`own${i}`);
    });
    return { agentId, threadId: pick(r, [`th-${agentId}`, `th-${agentId}`, "th-exec", null]), activeTurnId: pick(r, [null, "t1"]), revision: 1, messages };
  };
  const ops: any[] = [];
  const count = 4 + Math.floor(r() * 5);
  for (let i = 0; i < count; i++) {
    const kind = pick(r, ["syncDelivery", "syncMessages", "syncMessagesGiven", "refreshPositions", "reconcile", "emitQueue", "emitQueue", "queueSnapshot", "retry", "retry"] as const);
    const agentId = pick(r, AGENTS);
    log = [];
    let input: any;
    let result: any;
    let after: any = null;
    for (const snap of worldSnapshots.values()) snap.messages = Array.from({ length: Math.floor(r() * 5) }, (_, j) => (r() < 0.5 ? clone(pick(r, worldMessages)) : message(`w${j}`)));
    if (kind === "emitQueue" && r() < 0.5) {
      calm = true;
      for (const snap of worldSnapshots.values()) {
        snap.messages = [];
        sync.syncMailboxMessages(snap);
      }
      log = [];
    }
    const worldBefore = clone([...worldSnapshots.entries()]);
    if (kind === "syncDelivery") {
      const snapshot = snapshotWith(agentId);
      const id = pick(r, ["d1", "d2", "d3", "own0", "own1", "missing"]);
      if (r() < 0.6 && snapshot.messages.length) snapshot.messages[0].id = id;
      input = { snapshot: clone(snapshot), deliveryId: id };
      sync.syncDeliveryMessage(snapshot, id);
      after = snapshot;
    } else if (kind === "syncMessages" || kind === "syncMessagesGiven") {
      const snapshot = snapshotWith(agentId);
      const given = kind === "syncMessagesGiven" ? clone(worldMessages.filter(() => r() < 0.7)) : undefined;
      input = { snapshot: clone(snapshot), mailboxMessages: given ?? null };
      sync.syncMailboxMessages(snapshot, given);
      after = snapshot;
    } else if (kind === "refreshPositions") {
      const messages = snapshotWith(agentId).messages.map((m: any) => ({ ...m, ...(r() < 0.4 ? { delivery: { id: `d${1 + Math.floor(r() * 8)}`, status: pick(r, ["queued", "running"]), position: pick(r, [0, 1, 2]) } } : {}), ...(r() < 0.3 ? { exchange: { direction: "outgoing", deliveries: [{ id: `d${1 + Math.floor(r() * 8)}`, status: "queued", position: 3 }, { id: "d2", status: "completed", position: 9 }] } } : {}) }));
      input = { messages: clone(messages) };
      sync.refreshQueuePositions(messages);
      after = messages;
    } else if (kind === "reconcile") {
      input = { agent: { id: agentId, threadId: pick(r, [`th-${agentId}`, null]) } };
      sync.reconcilePersistedMailboxMessages(input.agent);
      after = clone([...worldSnapshots.entries()]);
    } else if (kind === "emitQueue") {
      input = { agentId };
      sync.emitQueue(agentId);
      after = clone([...worldSnapshots.entries()]);
    } else if (kind === "queueSnapshot") {
      input = { agentId };
      result = sync.queueSnapshot(agentId);
    } else {
      const mine = [...deliveries.values()].map((c) => c.delivery).filter((d) => d.recipientAgentId === agentId).map((d) => d.id);
      const ids = Array.from({ length: Math.floor(r() * 4) }, () => (r() < 0.7 && mine.length ? pick(r, mine) : `d${1 + Math.floor(r() * 8)}`));
      input = { agentId, turnId: pick(r, [undefined, "t1", "t9"]), deliveryIds: ids };
      sync.retryDeliveryReconciliation(agentId, input.turnId, ids);
      await new Promise((resolve) => setTimeout(resolve, 0));
      after = clone([...worldSnapshots.entries()]);
    }
    calm = false;
    ops.push({ kind, input, world: worldBefore, log: clone(log), after: clone(after), result: clone(result) });
  }
  scenarios.push({ ops });
}

writeFileSync(join(out, "mailbox-sync.json"), `${JSON.stringify({ scenarios })}\n`);
console.log("mailbox-sync:", scenarios.length, "scenarios", scenarios.reduce((n, s) => n + s.ops.length, 0), "ops");
