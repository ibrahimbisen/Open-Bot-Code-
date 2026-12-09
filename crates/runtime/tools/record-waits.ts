// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/waits.json: random operations on the REAL AgentWaits (src/backend/agent-waits/agent-waits.ts), the
// tool handler included (await_event, close_wait, list_waits with valid and invalid arguments, the zod error texts too).
// The store, the mailbox and the hooks are in-memory fakes behind logging proxies: every call (method, arguments, answer or
// thrown error) is recorded in call order, so the Rust replay can check the order and the arguments of every port call and
// answer them from the recording. Run from the repo root:
//   bun crates/runtime/tools/record-waits.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { INPUT_LIMITS } from "@codebot/contracts/input-limits";
import { AgentWaitError, AgentWaitLimitError } from "../../../src/backend/agent-waits/agent-wait-store";
import { AgentWaits } from "../../../src/backend/agent-waits/agent-waits";
import { ProviderSignInWaits } from "../../../src/backend/agent/provider-sign-in-waits";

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
const pick = <T>(r: () => number, list: readonly T[]): T => list[Math.floor(r() * list.length)] as T;

const AGENTS = ["ag", "ag2"];
const KNOWN = new Set(AGENTS);
const LIMIT_TEXT = `This agent already has ${INPUT_LIMITS.agentWaits} open waits. Close a wait with codebot.close_wait before you open another one.`;

const traces: any[] = [];
const coverage: Record<string, number> = {};
const bump = (k: string) => void (coverage[k] = (coverage[k] ?? 0) + 1);

for (let seed = 1; seed <= 36; seed++) {
  const r = rng(seed * 7717);
  let log: any[] = [];
  let clock = 0;
  let waitCounter = 0;
  const waits: any[] = [];
  const iso = () => new Date(Date.UTC(2026, 0, 1, 0, 0, clock++)).toISOString();
  const addWait = (agentId: string, routineId: string | null, requestMessageId: string) => {
    waits.push({
      id: `w${++waitCounter}`, agentId, note: `note ${waitCounter}`, requestMessageId, requestText: `request ${waitCounter}`,
      routineId, createdAt: iso(), wokenAt: null, wakeDeliveryId: null,
    });
  };
  // deliveries: id -> { status, taskId, agentId, turnId, text, sender }
  const deliveries = new Map<string, any>();
  const statuses = ["queued", "starting", "running", "completed", "failed"];
  for (let i = 0; i < 10; i++)
    deliveries.set(`d${i}`, { status: pick(r, statuses), taskId: pick(r, [null, null, "t1", "t2"]), agentId: pick(r, AGENTS), turnId: pick(r, ["turn1", "turn2", "turn3"]), text: `text d${i}`, sender: pick(r, ["user", "agent", "routine"]) });
  const routines = new Map<string, Set<string>>([["ag", new Set(["rt1", "rt2"])], ["ag2", r() < 0.5 ? new Set(["rt1"]) : new Set<string>()]]);
  // a trace where a store call now and then fails with a plain Error (the database broke): the error must go through
  const faultRate = pick(r, [0, 0, 0, 0.03]);
  const fault = () => {
    if (faultRate > 0 && r() < faultRate) throw new Error("store broke");
  };
  const sideThreads = new Set(["t1"]);
  for (let i = 0; i < Math.floor(r() * 8); i++) addWait(pick(r, AGENTS), pick(r, [null, "rt1", "rt2"]), `d${Math.floor(r() * 11)}`);
  // some traces start close to the limit of open waits
  if (r() < 0.3) for (let i = 0; i < INPUT_LIMITS.agentWaits - 2 - Math.floor(r() * 4); i++) addWait("ag", pick(r, [null, "rt1"]), `d${Math.floor(r() * 11)}`);
  for (const w of waits) if (r() < 0.25) (w.wokenAt = iso()), (w.wakeDeliveryId = `d${Math.floor(r() * 10)}`);

  const copy = (v: any) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
  const logged = <T extends object>(name: string, target: T): T =>
    new Proxy(target, {
      get(obj: any, prop: string) {
        const fn = obj[prop];
        if (typeof fn !== "function") return fn;
        return (...args: any[]) => {
          const entry: any = { p: `${name}.${prop}`, a: copy(args) };
          log.push(entry);
          try {
            const ret = fn.apply(obj, args);
            entry.r = copy(ret instanceof Map ? [...ret] : ret);
            return ret;
          } catch (error: any) {
            entry.e = { limit: error instanceof AgentWaitLimitError, message: String(error?.message ?? error) };
            throw error;
          }
        };
      },
    });
  const store = logged("store", {
    list: (agentId: string) => (fault(), copy(waits.filter((w) => w.agentId === agentId))),
    get: (agentId: string, waitId: string) => (fault(), copy(waits.find((w) => w.agentId === agentId && w.id === waitId) ?? null)),
    open: (input: any) => {
      fault();
      if (waits.filter((w) => w.agentId === input.agentId).length >= INPUT_LIMITS.agentWaits) throw new AgentWaitLimitError(LIMIT_TEXT);
      addWait(input.agentId, input.routineId, input.requestMessageId);
      const wait = waits[waits.length - 1];
      wait.requestText = input.requestText;
      wait.note = input.note;
      return copy(wait);
    },
    count: (agentId: string) => (fault(), waits.filter((w) => w.agentId === agentId).length),
    countByAgent: () => {
      fault();
      const m = new Map<string, number>();
      for (const w of waits) m.set(w.agentId, (m.get(w.agentId) ?? 0) + 1);
      return m;
    },
    delete: (agentId: string, waitId: string) => {
      fault();
      const i = waits.findIndex((w) => w.agentId === agentId && w.id === waitId);
      if (i < 0) return false;
      waits.splice(i, 1);
      return true;
    },
    forRoutineRun: (agentId: string, routineId: string) => copy(waits.filter((w) => w.agentId === agentId && (w.routineId === null || w.routineId === routineId))),
    markWoken: (agentId: string, ids: string[], deliveryId: string) => {
      fault();
      for (const w of waits) if (w.agentId === agentId && ids.includes(w.id)) (w.wokenAt = iso()), (w.wakeDeliveryId = deliveryId);
    },
    wokenBy: (deliveryId: string) => (fault(), copy(waits.filter((w) => w.wakeDeliveryId === deliveryId))),
  });
  const mailbox = logged("mailbox", {
    getDelivery: (id: string) => (deliveries.has(id) ? { delivery: { status: deliveries.get(id).status } } : null),
    taskIdForDelivery: (id: string) => deliveries.get(id)?.taskId ?? null,
    findDeliveriesByTurn: (agentId: string, turnId: string) =>
      [...deliveries].filter(([, d]) => d.agentId === agentId && d.turnId === turnId).map(([id, d]) => ({ delivery: { id, text: d.text, sender: { kind: d.sender } } })),
  });
  const hooks = logged("hooks", {
    emit: (event: any) => void 0,
    ownsRoutine: (agentId: string, routineId: string) => routines.get(agentId)?.has(routineId) ?? false,
    hasRoutine: (agentId: string) => (routines.get(agentId)?.size ?? 0) > 0,
    requireKnownAgent: (agentId: string) => {
      if (!KNOWN.has(agentId)) throw new Error(`Unknown agent ${agentId}.`);
    },
    isSideThread: (_agentId: string, taskId: string) => sideThreads.has(taskId),
  });
  const aw = new AgentWaits({ store: store as never, mailbox: mailbox as never, hooks: hooks as never });

  const strings = [undefined, null, "", "   ", "ok", "  padded  ", "x".repeat(INPUT_LIMITS.agentWaitNote), "x".repeat(INPUT_LIMITS.agentWaitNote + 1), "  x﻿", "ag", "ag2", "nobody", "rt1", "rt2", "rtX", "w1", "w2", "w9", 5, true, ["a"], { a: 1 }, "é".repeat(130), "😀".repeat(70)];
  const ids = () => pick(r, ["w1", "w2", "w3", "w4", "w9", "  w1 ", "", undefined, 3]);
  const argsFor = (tool: string): any => {
    const k = r();
    if (k < 0.05) return pick(r, [undefined, null, "text", 4, [], true]);
    const o: any = {};
    if (tool === "await_event") {
      if (r() < 0.95) o.note = r() < 0.85 ? pick(r, ["wait for it", "  spaced note ", "é note"]) : pick(r, strings);
      if (r() < 0.45) o.routineId = r() < 0.7 ? pick(r, ["rt1", "rt2"]) : pick(r, strings);
    } else if (tool === "close_wait") {
      if (r() < 0.9) o.waitId = r() < 0.6 ? pick(r, ["w1", "w2", "w3", "w4"]) : ids();
      if (r() < 0.4) o.agentId = pick(r, strings);
    } else {
      if (r() < 0.5) o.agentId = pick(r, strings);
    }
    if (r() < 0.12) o[pick(r, ["extra", "waitId", "note", "other"])] = pick(r, strings);
    return o;
  };

  const ops: any[] = [];
  const OPS = 60;
  for (let n = 0; n < OPS; n++) {
    log = [];
    const agentId = pick(r, AGENTS);
    const kind = pick(r, ["list", "cancel", "sideThreadOfWait", "wakeForRun", "wakeForRun", "markWoken", "countByAgent", "wokenBy", "tool", "tool", "tool", "tool", "tool", "tool", "tool", "addWait", "setDelivery"]);
    let op: any = { op: kind };
    let ret: any = null;
    let err: string | null = null;
    try {
      if (kind === "list") {
        op = { op: kind, agentId };
        ret = aw.list(agentId);
      } else if (kind === "cancel") {
        op = { op: kind, agentId, waitId: pick(r, ["w1", "w2", "w3", "w9"]) };
        aw.cancel(op.agentId, op.waitId);
      } else if (kind === "sideThreadOfWait") {
        op = { op: kind, agentId, waitId: pick(r, ["w1", "w2", "w3", "w4", "w9"]) };
        ret = aw.sideThreadOfWait(op.agentId, op.waitId);
      } else if (kind === "wakeForRun") {
        op = { op: kind, agentId, routineId: pick(r, ["rt1", "rt2"]), deliveryId: pick(r, ["d0", "d1", "d2", "d3", "dNew"]), waitId: pick(r, [null, null, "w1", "w2", "w3", "w9"]), runTaskId: pick(r, [null, "t1", "t2"]) };
        ret = [...aw.wakeForRun({ agentId, routineId: op.routineId }, op.deliveryId, op.waitId, op.runTaskId)];
      } else if (kind === "markWoken") {
        op = { op: kind, agentId, waitIds: pick(r, [[], ["w1"], ["w1", "w2"], ["w9"]]), deliveryId: pick(r, ["d0", "dNew"]) };
        aw.markWoken(op.agentId, op.waitIds, op.deliveryId);
      } else if (kind === "countByAgent") {
        ret = [...aw.countByAgent()];
      } else if (kind === "wokenBy") {
        op = { op: kind, deliveryId: pick(r, ["d0", "d1", "d2", "d3", "dNew"]) };
        ret = aw.wokenBy(op.deliveryId);
      } else if (kind === "addWait") {
        // a state change the fake makes outside the class (another module opens a wait): not an AgentWaits call
        op = { op: kind, agentId, routineId: pick(r, [null, "rt1"]), requestMessageId: `d${Math.floor(r() * 11)}` };
        addWait(op.agentId, op.routineId, op.requestMessageId);
        op.wait = copy(waits[waits.length - 1]);
      } else if (kind === "setDelivery") {
        const id = `d${Math.floor(r() * 11)}`;
        const d = { status: pick(r, statuses), taskId: pick(r, [null, "t1", "t2"]), agentId: pick(r, AGENTS), turnId: pick(r, ["turn1", "turn2", "turn3"]), text: `text ${id}`, sender: pick(r, ["user", "agent", "routine"]) };
        deliveries.set(id, d);
        op = { op: kind, id, delivery: d };
      } else {
        const tool = pick(r, ["await_event", "await_event", "close_wait", "close_wait", "list_waits", "list_waits", "other_tool"]);
        // the recording is JSON: call the class with exactly what the file holds (`undefined` members are gone)
        const params = JSON.parse(JSON.stringify({ tool, turnId: pick(r, ["turn1", "turn2", "turn3"]), arguments: argsFor(tool) }));
        const caller = { agentId, inExecutionThread: r() < 0.06 };
        op = { op: "tool", params, caller };
        const response: any = aw.handleTool(params as never, caller);
        ret = response === null ? null : { success: response.success, text: response.contentItems[0].text };
        const shape = ret === null ? "null" : ret.success ? "ok" : `fail:${ret.text.slice(0, 40)}`;
        bump(`tool:${tool}:${shape}`);
        if (ret?.text.includes('"waitIds"')) bump("await:continued");
        if (ret?.text.includes("already has")) bump("await:limit");
        if (ret?.text.includes("nearLimit")) bump("await:nearLimit");
      }
    } catch (error: any) {
      err = String(error?.message ?? error);
      bump(`throws:${error instanceof AgentWaitError ? "wait" : "other"}`);
    }
    bump(`op:${op.op}`);
    ops.push({ ...op, log, ret, err });
  }
  traces.push({ seed, ops });
}

// ---- ProviderSignInWaits (an EventEmitter; the Rust service sends the events over a channel) ------------------------------
const signIn: any[] = [];
for (let seed = 1; seed <= 40; seed++) {
  const r = rng(seed * 31013);
  const existing = new Set(["ag", "ag2", "ag3"]);
  const calls: string[] = [];
  const waits = new ProviderSignInWaits((agentId) => (calls.push(agentId), existing.has(agentId)));
  const events: any[] = [];
  waits.on("signInWait", (wait) => events.push(wait));
  const ops: any[] = [];
  for (let n = 0; n < 40; n++) {
    calls.length = 0;
    events.length = 0;
    const kind = pick(r, ["note", "note", "note", "status", "status", "remove"]);
    let op: any;
    if (kind === "note") {
      op = { op: "note", agentId: pick(r, ["ag", "ag2", "ag3", "gone"]), provider: pick(r, ["codex", "claude", "gemini"]) };
      waits.note(op.agentId, op.provider);
    } else if (kind === "status") {
      const providers = pick(r, [undefined, [], [{ id: "codex", state: "available" }], [{ id: "claude", state: "signed-out" }, { id: "gemini", state: "available" }], [{ id: "codex", state: "available" }, { id: "claude", state: "available" }, { id: "gemini", state: "available" }]]);
      op = { op: "status", status: providers === undefined ? {} : { providers } };
      waits.statusChanged(op.status as never);
    } else {
      op = { op: "remove", agentId: pick(r, ["ag", "ag2", "ag3"]) };
      existing.delete(op.agentId);
    }
    ops.push({ ...op, events: [...events], exists: [...calls] });
  }
  signIn.push({ seed, ops });
}

writeFileSync(join(out, "waits.json"), JSON.stringify({ traces, signIn }));
console.log("wrote waits.json", traces.length, "traces", traces.reduce((n, t) => n + t.ops.length, 0), "ops");
console.log(JSON.stringify(Object.fromEntries(Object.entries(coverage).sort())));
