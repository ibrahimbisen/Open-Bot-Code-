// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/conversation-runtime.json: random operation sequences on the REAL ConversationRuntime with an
// in-memory store that behaves like the database (pages, deleted ids, change detection by content, revisions, savepoint
// rollback). Every step records the result, the store calls, the published events and probes of the whole state.
// Run from the repo root:  bun crates/runtime/tools/record-conversation-runtime.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { ConversationRuntime } from "../../../src/backend/agent/conversation-runtime";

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
const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v));
const canon = (v: any): string => JSON.stringify(v, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : 1))) : x));

let clock = 1_000_000;
Date.now = () => clock;

const AGENTS = ["a1", "a2", "a3"];
const THREADS = ["x1", "x2", "x3"];
const sum = (s: any) => (s ? { g: s.agentId, t: s.threadId, a: s.activeTurnId, r: s.revision, m: s.messages.map((m: any) => [m.id, m.text, m.status]) } : null);

function makeMessage(counter: { n: number }, r: () => number, active: string | null) {
  const n = counter.n++;
  const streaming = active !== null && r() < 0.4;
  const m: any = { id: `n${n}`, author: pick(r, ["user", "assistant"]), source: "x", status: streaming ? "streaming" : "completed", createdAt: new Date(2026, 0, 1, 0, Math.floor(n / 60), n % 60).toISOString(), text: pick(r, ["hi", "ok", "a longer text", "z"]) };
  if (streaming) m.turnId = active;
  return m;
}

function scenario(seed: number) {
  const r = rng(seed * 7919);
  const counter = { n: 100 };
  const setup: any = {
    agents: { a1: { threadId: "th-a1", updatedAt: "u1" }, a2: { threadId: "th-a2", updatedAt: "u2" }, a3: { threadId: null, updatedAt: "u3" } },
    threads: {} as Record<string, any>,
    deleted: {} as Record<string, string[]>,
  };
  for (const t of ["th-a1", "th-a2", "x1", "x2", "x3"]) {
    const active = r() < 0.3 ? "turnA" : null;
    const count = Math.floor(r() * 4);
    const messages: any[] = [];
    for (let i = 0; i < count; i++) messages.push(makeMessage(counter, r, active));
    setup.threads[t] = { revision: 3, activeTurnId: active, messages };
    if (r() < 0.2 && messages.length) setup.deleted[t] = [messages[0].id];
  }
  const data = clone({ threads: setup.threads, deleted: setup.deleted });
  const agents = clone(setup.agents);
  let depth = 0;
  const stack: any[] = [];
  let calls: any[] = [];
  const thread = (t: string) => (data.threads[t] ??= { revision: 0, activeTurnId: null, messages: [] });
  const database: any = {
    connection: {
      get isTransaction() {
        return depth > 0;
      },
      exec(sql: string) {
        if (sql === "BEGIN IMMEDIATE" || sql.startsWith("SAVEPOINT")) {
          stack.push(clone({ threads: data.threads, deleted: data.deleted }));
          depth += 1;
        } else if (sql === "COMMIT" || sql.startsWith("RELEASE")) {
          stack.pop();
          depth -= 1;
        } else if (sql === "ROLLBACK" || sql.startsWith("ROLLBACK TO")) {
          const back = stack.pop();
          data.threads = back.threads;
          data.deleted = back.deleted;
          depth -= 1;
        }
      },
    },
    readConversationPage(agentId: string, threadId: string | null, _c: any, _l: number) {
      calls.push({ k: "read", agent: agentId, thread: threadId });
      const t = threadId ? thread(threadId) : { revision: 0, activeTurnId: null, messages: [] };
      return { agentId, threadId: threadId ?? null, activeTurnId: t.activeTurnId, revision: t.revision, messages: clone(t.messages.slice(-100)) };
    },
    deletedConversationMessageIds(t: string) {
      calls.push({ k: "deleted", thread: t });
      return new Set(data.deleted[t] ?? []);
    },
    changedConversationMessages(t: string, msgs: any[]) {
      const stored = thread(t).messages;
      const ret = msgs.filter((m) => {
        const old = stored.find((x: any) => x.id === m.id);
        return !old || canon(old) !== canon(m);
      });
      calls.push({ k: "changed", thread: t, ids: msgs.map((m) => m.id), ret: ret.map((m) => m.id) });
      return ret;
    },
    persistConversationChanges(i: any) {
      const t = thread(i.threadId);
      for (const m of i.changedMessages) {
        const at = t.messages.findIndex((x: any) => x.id === m.id);
        if (at === -1) t.messages.push(clone(m));
        else t.messages[at] = clone(m);
      }
      t.messages = t.messages.filter((m: any) => !i.removedMessageIds.includes(m.id));
      t.activeTurnId = i.activeTurnId;
      t.revision += 1;
      calls.push({ k: "persist", agent: i.agentId, thread: i.threadId, active: i.activeTurnId, changed: i.changedMessages.map((m: any) => m.id), removed: i.removedMessageIds, event: i.eventType, detail: i.detail, ret: t.revision });
      return t.revision;
    },
    persistStreamingMessage(i: any) {
      const t = thread(i.snapshot.threadId);
      const m = i.snapshot.messages.find((x: any) => x.id === i.messageId);
      const at = t.messages.findIndex((x: any) => x.id === i.messageId);
      if (m) {
        if (at === -1) t.messages.push(clone(m));
        else t.messages[at] = clone(m);
      }
      t.activeTurnId = i.snapshot.activeTurnId;
      t.revision += 1;
      calls.push({ k: "stream", thread: i.snapshot.threadId, id: i.messageId, event: i.eventType, detail: i.detail, ret: t.revision });
      return t.revision;
    },
  };
  const store: any = {
    get: (id: string) => (agents[id] ? { id, ...agents[id] } : undefined),
    ownsThread: (t: string) => Object.values(agents).some((a: any) => a.threadId === t),
    ensureThreadIdNow(id: string) {
      calls.push({ k: "ensureThread", agent: id });
      const a = agents[id];
      a.threadId ??= `th-${id}`;
      return a.threadId;
    },
    restoreThreadIdentity(id: string, threadId: string | null, updatedAt: string) {
      calls.push({ k: "restore", agent: id, thread: threadId });
      agents[id].threadId = threadId;
      agents[id].updatedAt = updatedAt;
    },
    database,
  };
  let events: any[] = [];
  const runtime = new ConversationRuntime(store, (e: any) => events.push({ type: e.type, s: sum(e.snapshot) }), () => Object.entries(agents).map(([id, a]: any) => ({ id, ...a })));

  const target = (t: any) => (t.kind === "agent" ? runtime.loadedSnapshot(t.id) : runtime.loadedExecutionSnapshot(t.id));
  function muts(snap: any): any[] {
    const list: any[] = [];
    const k = 1 + Math.floor(r() * 2);
    for (let i = 0; i < k; i++) {
      const c = r();
      const ids = snap.messages.map((m: any) => m.id);
      if (c < 0.4) list.push({ k: "add", msg: makeMessage(counter, r, snap.activeTurnId) });
      else if (c < 0.6 && ids.length) list.push({ k: "text", id: pick(r, ids), text: pick(r, ["edited", "more", "x"]) });
      else if (c < 0.72 && ids.length) list.push({ k: "remove", id: pick(r, ids) });
      else if (c < 0.85) list.push({ k: "active", turn: snap.activeTurnId ? null : "turnB" });
      else if (ids.length) list.push({ k: "status", id: pick(r, ids), status: pick(r, ["completed", "streaming"]) });
    }
    return list;
  }
  function apply(snap: any, list: any[]) {
    for (const m of list) {
      if (m.k === "add") snap.messages.push(clone(m.msg));
      else if (m.k === "text") {
        const x = snap.messages.find((y: any) => y.id === m.id);
        if (x) x.text = m.text;
      } else if (m.k === "remove") {
        const i = snap.messages.findIndex((y: any) => y.id === m.id);
        if (i !== -1) snap.messages.splice(i, 1);
      } else if (m.k === "active") snap.activeTurnId = m.turn;
      else if (m.k === "status") {
        const x = snap.messages.find((y: any) => y.id === m.id);
        if (x) x.status = m.status;
      }
    }
  }
  function tx(kind: string, agent: string, thread: string | null, depthLeft: number): any {
    const spec: any = { kind, agent, thread };
    try {
      const work = (t: any) => {
        spec.muts = muts(t.snapshot);
        apply(t.snapshot, spec.muts);
        if (depthLeft > 0 && r() < 0.6) {
          const innerKind = r() < 0.7 ? "conv" : "thread";
          const inner = tx(innerKind, agent, innerKind === "thread" ? (kind === "thread" ? thread : pick(r, ["th-a1", ...THREADS])) : null, depthLeft - 1);
          spec.inner = inner;
          spec.innerCaught = r() < 0.5;
          if (inner.err && !spec.innerCaught) throw new Error(inner.err);
        }
        spec.fail = r() < 0.2;
        if (spec.fail) throw new Error("boom");
        return { result: 1, snapshot: t.snapshot };
      };
      if (kind === "conv") runtime.withConversationTransaction(agent, work);
      else runtime.withThreadTransaction(agent, thread as string, work);
    } catch (e: any) {
      spec.err = e.message;
    }
    return spec;
  }

  const steps: any[] = [];
  const ext = ["e1", "e2"];
  for (let i = 0; i < 16; i++) {
    const picked = pick(r, ["ensure", "ensure", "snapshot", "emitLive", "emitLive", "emitLive", "emitFresh", "emitReplaced", "set", "register", "forgetDeleted", "forgetAgent", "forgetThread", "forgetHistory", "evictIdle", "remember", "bind", "tx", "tx"]);
    const op = i === 0 ? "ensure" : i === 1 ? "register" : picked;
    (globalThis as any).Bun.gc(true); // an evicted snapshot is kept only by a WeakRef: drop it so the TS reloads it, as the Rust runtime does
    clock += r() < 0.15 ? 11 * 60_000 : 1000;
    const step: any = { op, clock };
    let result: any = null;
    try {
      switch (op) {
        case "ensure": {
          step.agent = pick(r, ["a1", "a1", "a2", "a3", "a9"]);
          step.thread = pick(r, [null, "th-a1", "th-a2", "x1", "x2", "e1", "e2", "th-other"]);
          if (i === 0) {
            step.agent = "a1";
            step.thread = "th-a1";
          }
          result = sum(runtime.ensureSnapshot(step.agent, step.thread));
          break;
        }
        case "snapshot":
          step.agent = pick(r, AGENTS);
          result = sum(runtime.snapshot(step.agent));
          break;
        case "emitLive":
        case "emitFresh": {
          step.target = r() < 0.6 ? { kind: "agent", id: pick(r, AGENTS) } : { kind: "exec", id: pick(r, THREADS) };
          step.eventType = pick(r, [undefined, undefined, "turn.completed", "message.created"]);
          const live: any = target(step.target);
          if (!live) {
            result = "skip";
            break;
          }
          step.muts = muts(live);
          const subject = op === "emitFresh" ? clone(live) : live;
          apply(subject, step.muts);
          runtime.emitConversation(subject, step.eventType);
          result = sum(subject);
          break;
        }
        case "emitReplaced": {
          step.target = r() < 0.6 ? { kind: "agent", id: pick(r, AGENTS) } : { kind: "exec", id: pick(r, THREADS) };
          const live: any = target(step.target);
          if (!live || live.messages.length === 0) {
            result = "skip";
            break;
          }
          step.messageId = pick(r, live.messages.map((m: any) => m.id));
          step.text = pick(r, ["delta1", "delta2"]);
          live.messages.find((m: any) => m.id === step.messageId).text = step.text;
          runtime.emitReplacedMessage(live, step.messageId, "message.delta");
          result = sum(live);
          break;
        }
        case "set": {
          step.agent = pick(r, AGENTS);
          const th = pick(r, [agents[step.agent].threadId, agents[step.agent].threadId, "x1", "x2"]);
          const active = r() < 0.4 ? "turnA" : null;
          const ms: any[] = [];
          for (let k = Math.floor(r() * 4); k > 0; k--) ms.push(makeMessage(counter, r, active));
          step.snapshot = { agentId: step.agent, threadId: th, activeTurnId: active, revision: Math.floor(r() * 9), messages: ms };
          runtime.setSnapshot(step.agent, clone(step.snapshot));
          break;
        }
        case "register": {
          step.kind = pick(r, ["task", "channel", "exec"]);
          step.agent = pick(r, ["a1", "a1", "a2"]);
          step.thread = pick(r, THREADS);
          step.channel = "ch1";
          if (i === 1) {
            step.kind = "exec";
            step.agent = "a1";
            step.thread = "x1";
          }
          if (step.kind === "task") runtime.registerTaskThread(step.agent, step.thread);
          else if (step.kind === "channel") runtime.registerChannelThread(step.agent, step.thread, step.channel);
          else runtime.registerExecutionThread(step.agent, step.thread);
          break;
        }
        case "forgetDeleted": {
          step.agent = pick(r, AGENTS);
          step.thread = pick(r, [agents[step.agent].threadId ?? "th-a1", "x1", "x2"]);
          const ids = (data.threads[step.thread]?.messages ?? []).map((m: any) => m.id);
          step.messageId = ids.length && r() < 0.8 ? pick(r, ids) : "nope";
          step.revision = 3 + Math.floor(r() * 6);
          step.storeDelete = r() < 0.7;
          if (step.storeDelete) {
            (data.deleted[step.thread] ??= []).push(step.messageId);
            const t = data.threads[step.thread];
            if (t) t.messages = t.messages.filter((m: any) => m.id !== step.messageId);
          }
          result = sum(runtime.forgetDeletedMessage(step.agent, step.thread, step.messageId, step.revision));
          break;
        }
        case "forgetAgent":
          step.agent = pick(r, AGENTS);
          runtime.forgetAgent(step.agent);
          break;
        case "forgetThread":
          step.thread = pick(r, THREADS);
          runtime.forgetExecutionThread(step.thread);
          break;
        case "forgetHistory":
          step.thread = pick(r, ["th-a1", ...THREADS]);
          runtime.forgetDeletedHistory(step.thread);
          break;
        case "evictIdle":
          step.now = clock;
          runtime.evictIdleSnapshots(clock);
          break;
        case "remember": {
          step.agent = pick(r, AGENTS);
          const live = runtime.loadedSnapshot(step.agent);
          if (live) runtime.rememberConversationSignature(live);
          break;
        }
        case "bind":
          step.ext = pick(r, ext);
          step.agent = "a1";
          step.public = pick(r, ["x1", "x2", "th-a1"]);
          runtime.bindThread(step.ext, step.agent, step.public);
          break;
        case "tx": {
          const kind = r() < 0.6 ? "conv" : "thread";
          step.spec = tx(kind, pick(r, ["a1", "a2", "a3", "a9"]), kind === "thread" ? pick(r, ["th-a1", ...THREADS]) : null, 2);
          break;
        }
      }
    } catch (e: any) {
      result = { err: e.message };
    }
    step.result = result;
    step.calls = calls;
    step.events = events;
    const work = (agent: string) => ({
      w: runtime.workingSnapshot(agent)?.threadId ?? null,
      any: runtime.anyWorkingSnapshot(agent)?.threadId ?? null,
      task: runtime.workingTaskSnapshots(agent).map((s) => s.threadId),
      chan: runtime.workingChannelSnapshots(agent).map((s) => s.threadId),
    });
    step.probe = {
      agents: Object.fromEntries(AGENTS.map((a) => [a, { s: sum(runtime.loadedSnapshot(a)), pub: runtime.hasPublishedConversation(a), ...work(a) }])),
      exec: Object.fromEntries(THREADS.map((t) => [t, { s: sum(runtime.loadedExecutionSnapshot(t)), is: runtime.isExecutionThread(t), task: runtime.isTaskThread(t), chan: runtime.channelForThread(t) }])),
      db: Object.fromEntries(Object.entries(data.threads).sort().map(([k, v]: any) => [k, [v.revision, v.activeTurnId, v.messages.map((m: any) => m.id)]])),
      identity: Object.fromEntries(AGENTS.map((a) => [a, agents[a].threadId])),
    };
    steps.push(step);
    calls = [];
    events = [];
  }
  runtime.dispose();
  return { setup, steps };
}

const scenarios: any[] = [];
for (let seed = 1; seed <= 55; seed++) scenarios.push(scenario(seed));
writeFileSync(join(out, "conversation-runtime.json"), JSON.stringify({ scenarios }));
console.log("wrote conversation-runtime.json", scenarios.length);
