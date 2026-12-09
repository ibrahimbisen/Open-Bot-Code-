// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/agent-memories.json: the REAL AgentMemories (staging, finishTurn, applyReview, tools) on a real
// SQLite database through the real AgentMemoryStore. Every call that the Rust port makes through its backend and host
// traits is logged with its result (the Rust replay feeds the recorded results back and compares the calls, the events
// and the return values step by step). Run from the repo root:  bun crates/runtime/tools/record-agent-memories.ts
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { AgentMemories } from "../../../src/backend/agent/agent-memories";
import { AgentMemoryStore, AgentMemorySelectionError } from "../../../src/backend/agent-memory-store";
import { CodeBotDatabase } from "../../../src/backend/codebot-database";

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

const root = mkdtempSync(join(tmpdir(), "agent-memories-"));
const db = new CodeBotDatabase(join(root, "codebot.db"));
await Effect.runPromise(db.initialize() as never);
db.connection.exec("PRAGMA foreign_keys = OFF");

// ---- logging wrappers on the real store (the Rust backend trait) ----
let log: any[] = [];
let quiet = 0;
const proto: any = AgentMemoryStore.prototype;
const LOGGED = ["limit", "list", "get", "createManual", "updateManual", "saveAutomatic", "delete", "clear", "duplicate", "forHost", "listSelections", "getSelection", "selectionState", "setInclusions", "initializeSelection", "search", "listPage", "withMemoryTransaction"];
const plain = (v: any) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
function errorOf(e: any) {
  return { selection: e instanceof AgentMemorySelectionError, message: String(e?.message ?? e) };
}
for (const name of LOGGED) {
  const original = proto[name] ?? Object.getPrototypeOf(proto)[name];
  proto[name] = function (...args: any[]) {
    if (quiet > 0) return original.apply(this, args);
    if (name === "withMemoryTransaction") {
      const entry: any = { k: "tx" };
      log.push(entry);
      try {
        const ret = original.apply(this, args);
        entry.ret = plain(ret);
        return ret;
      } catch (e) {
        entry.threw = errorOf(e);
        throw e;
      }
    }
    const entry: any = { k: "store", m: name, args: plain(args) };
    log.push(entry);
    quiet += 1;
    try {
      const ret = original.apply(this, args);
      entry.ret = plain(ret);
      return ret;
    } catch (e) {
      entry.threw = errorOf(e);
      throw e;
    } finally {
      quiet -= 1;
    }
  };
}
const helper = new AgentMemoryStore(db); // unlogged reads for the scenario generator
const peek = <T>(f: () => T): T => {
  quiet += 1;
  try {
    return f();
  } finally {
    quiet -= 1;
  }
};

// ---- the host (conversation runtime and events) with logging ----
const conversation = {
  requireKnownAgent(agentId: string) {
    const entry: any = { k: "conv", m: "requireKnownAgent", args: [agentId] };
    log.push(entry);
    if (agentId.startsWith("ghost")) {
      entry.threw = { selection: false, message: `Unknown agent ${agentId}` };
      throw new Error(`Unknown agent ${agentId}`);
    }
    entry.ret = { id: agentId };
    return { id: agentId };
  },
  unloadAgentThreads(agentId: string) {
    log.push({ k: "conv", m: "unloadAgentThreads", args: [agentId] });
  },
  publicThreadId(agentId: string, threadId: string) {
    const ret = `public:${threadId}`;
    log.push({ k: "conv", m: "publicThreadId", args: [agentId, threadId], ret });
    return ret;
  },
};
const emit = (event: any) => log.push({ k: "emit", event: plain(event) });
const emitError = (code: string, error: unknown, agentId?: string) =>
  log.push({ k: "error", code, message: String((error as any)?.message ?? error), agentId: agentId ?? null });
const redact = (value: string) => value.replace(/secret-\d+/g, "[redacted]");

const WORDS = ["coffee", "tea", "deploy", "Kubernetes", "release", "日本語", "über", "naïve", "cloudflare", "worker", "notes", "dark mode", "tabs", "spaces", "secret-1", "secret-22", "café", "emoji\u{1F600}", "a_b", "x"];
const SITES = ["github.com", "https://www.Example.org/path", "docs.rs", "", "not a host!!", 7, "x.com"];
const sentence = (r: () => number, n: number) => Array.from({ length: n }, () => pick(r, WORDS)).join(" ");

const scenarios: any[] = [];
const AGENTS = ["a1", "a2"];
let scenarioNo = 0;
for (let seed = 1; seed <= 32; seed++) {
  const r = rng(seed * 7919);
  scenarioNo += 1;
  const limit = pick(r, [3, 5, 8, 256, 256]);
  const big = r() < 0.08;
  const agentPrefix = `s${seed}`;
  const agents = AGENTS.map((a) => `${agentPrefix}-${a}`);
  const memories = new AgentMemories({
    store: { database: db } as never,
    conversation: conversation as never,
    emit,
    emitError,
    limit: () => limit,
  });
  const known = new Set<string>();
  const knownIds: string[] = [];
  const remember = (agentId: string) => {
    for (const memory of peek(() => helper.list(agentId))) if (!known.has(memory.id)) (known.add(memory.id), knownIds.push(memory.id));
  };
  const memoryRef = (agentId: string) => {
    const own = peek(() => helper.list(agentId));
    const roll = r();
    if (roll < 0.8 && own.length > 0) return pick(r, own).id;
    if (roll < 0.9 && knownIds.length > 0) return pick(r, knownIds);
    return pick(r, ["no-such-memory", "", "x".repeat(130), 7 as any]);
  };
  const strRef = (agentId: string): string => {
    const id = memoryRef(agentId);
    return typeof id === "string" ? id : "no-such-memory";
  };
  const revisionFor = (agentId: string, memoryId: string) => {
    const selection = peek(() => helper.getSelection(agentId, memoryId));
    const base = selection?.revision ?? 0;
    return r() < 0.92 ? base : base + pick(r, [-1, 1, 2]);
  };
  const text = () => {
    if (big && r() < 0.7) return sentence(r, 6) + " " + "z".repeat(330 + Math.floor(r() * 90)) + r().toString().slice(2, 6);
    return sentence(r, 1 + Math.floor(r() * 8)) + (r() < 0.5 ? ` ${Math.floor(r() * 60)}` : "");
  };
  const turns = ["t1", "t2", "t3"].map((t) => `${agentPrefix}-${t}`);
  const steps: any[] = [];
  const nSteps = 35 + Math.floor(r() * 25);
  for (let i = 0; i < nSteps; i++) {
    const agentId = r() < 0.06 ? `ghost-${seed}` : pick(r, agents);
    const turnId = pick(r, turns);
    const callId = `${turnId}:c${i}`;
    let roll = r();
    if (i < 6) roll = pick(r, [0.0, 0.3, 0.05, 0.7]); // start with real writes
    let step: any;
    if (roll < 0.28) {
      const args: any = { text: r() < 0.03 ? pick(r, ["", "   ", "x".repeat(501), 5 as any]) : text() };
      if (r() < 0.3) args.inclusion = pick(r, ["essential", "essential", "searchable", "searchable", "searchable", "searchable", "searchable", "automatic" as any]);
      if (r() < 0.2) args.site = pick(r, ["github.com", "github.com", "https://www.Example.org/path", "docs.rs", "x.com", "", "not a host!!", 7]);
      if (r() < 0.3) args.memoryId = memoryRef(agentId);
      step = { op: "tool", tool: "remember", args, agentId, turnId, callId };
    } else if (roll < 0.36) {
      step = { op: "tool", tool: "forget_memory", args: r() < 0.03 ? pick(r, [{}, { memoryId: "" }, null, "x"]) : { memoryId: memoryRef(agentId) }, agentId, turnId, callId };
    } else if (roll < 0.46) {
      const own = peek(() => helper.list(agentId));
      const query = r() < 0.5 && own.length > 0 ? pick(r, own).text.split(" ")[0]! : pick(r, WORDS);
      const args: any = r() < 0.03 ? pick(r, [{}, { query: "" }, { query: "  " }, { query: "x".repeat(300) }, { query: 5 }, { query: "a", extra: 1 }, { query: "a", limit: 2.5 }, { query: "a", limit: "3" }, null, "q"]) : { query };
      if (typeof args === "object" && args && r() < 0.3 && args.query === query) args.limit = pick(r, [1, 2, 5, 10, 11, 0, -3, 100]);
      step = { op: "tool", tool: "search_memories", args, agentId, turnId, callId };
    } else if (roll < 0.52) {
      const args: any = r() < 0.1 ? pick(r, [{ after: 5 }, { after: "" }, { extra: 1 }, null, "x"]) : r() < 0.4 && knownIds.length ? { after: pick(r, knownIds) } : r() < 0.3 ? { after: null } : {};
      step = { op: "tool", tool: "list_memories", args, agentId, turnId, callId };
    } else if (roll < 0.62) {
      const own = peek(() => helper.list(agentId));
      const n = r() < 0.05 ? pick(r, [0, 26]) : 1 + Math.floor(r() * Math.min(3, Math.max(1, own.length)));
      const changes = Array.from({ length: n }, () => {
        const memoryId = memoryRef(agentId);
        return { memoryId, inclusion: pick(r, ["essential", "searchable", "searchable", "essential"]), expectedRevision: typeof memoryId === "string" ? revisionFor(agentId, memoryId) : 0 };
      });
      if (n > 1 && r() < 0.15) changes[1] = { ...changes[0]! };
      step = { op: "tool", tool: "set_memory_inclusion", args: r() < 0.06 ? pick(r, [{}, { changes: [] }, { changes: "x" }, { changes: [{ memoryId: "a" }] }]) : { changes }, agentId, turnId, callId };
    } else if (roll < 0.64) {
      step = { op: "tool", tool: pick(r, ["send_message", "list_tables", "web_search"]), args: {}, agentId, turnId, callId };
    } else if (roll < 0.74) {
      step = { op: "finishTurn", turnId, status: pick(r, ["completed", "completed", "completed", "failed", "interrupted"]) };
    } else if (roll < 0.79) {
      step = { op: "create", agentId, text: text() };
    } else if (roll < 0.83) {
      step = { op: "update", agentId, memoryId: strRef(agentId), text: text() };
    } else if (roll < 0.86) {
      step = { op: "delete", agentId, memoryId: strRef(agentId) };
    } else if (roll < 0.88) {
      step = { op: "clear", agentId };
    } else if (roll < 0.9) {
      step = { op: "duplicate", source: agents[0], target: pick(r, [agents[1]!, `${agentPrefix}-a3`]) };
    } else if (roll < 0.93) {
      const memoryId = strRef(agentId);
      step = { op: "userInclusion", agentId, changes: [{ memoryId, inclusion: pick(r, ["essential", "searchable", "automatic"]), expectedRevision: revisionFor(agentId, memoryId) }] };
    } else if (roll < 0.95) {
      step = { op: "initializeSelection", agentId };
    } else if (roll < 0.97) {
      step = { op: "read", agentId, which: pick(r, ["list", "listFor", "essentialFor", "selectionState", "limit", "reviewBase"]) };
    } else {
      // applyReview with a base read first
      const own = peek(() => helper.list(agentId));
      const operations: any[] = [];
      const count = 1 + Math.floor(r() * 4);
      for (let k = 0; k < count; k++) {
        const kind = pick(r, ["add", "update", "forget", "add"]);
        if (kind === "add") operations.push({ type: "add", text: text(), inclusion: pick(r, ["essential", "searchable"]), ...(r() < 0.3 ? { site: pick(r, SITES.filter((s) => typeof s === "string") as string[]) } : {}) });
        else if (kind === "update") operations.push({ type: "update", memoryId: strRef(agentId), text: text(), ...(r() < 0.3 ? { site: pick(r, SITES.filter((s) => typeof s === "string") as string[]) } : {}) });
        else operations.push({ type: "forget", memoryId: strRef(agentId) });
      }
      step = { op: "applyReview", agentId, operations, turnId: `review-${i}`, clearBetween: r() < 0.1, mutateBetween: r() < 0.3 };
    }

    // ---- run the step ----
    log = [];
    let ret: any;
    let threw: any = null;
    let base: any = null;
    try {
      switch (step.op) {
        case "tool":
          step.turnRunning = r() < 0.75;
          ret = memories.handleTool({ threadId: "thr", turnId: step.turnId, callId: step.callId, namespace: "codebot", tool: step.tool, arguments: step.args } as never, step.agentId, redact, step.turnRunning);
          break;
        case "finishTurn":
          ret = [...memories.finishTurn(step.turnId, step.status).entries()];
          break;
        case "create":
          ret = memories.create({ agentId: step.agentId, text: step.text } as never);
          break;
        case "update":
          ret = memories.update({ agentId: step.agentId, memoryId: step.memoryId, text: step.text } as never);
          break;
        case "delete":
          ret = memories.delete({ agentId: step.agentId, memoryId: step.memoryId } as never) ?? null;
          break;
        case "clear":
          ret = memories.clear(step.agentId) ?? null;
          break;
        case "duplicate":
          ret = memories.duplicate(step.source, step.target) ?? null;
          break;
        case "userInclusion":
          ret = memories.setInclusions({ agentId: step.agentId, changes: step.changes } as never);
          break;
        case "initializeSelection":
          ret = memories.initializeSelection(step.agentId) ?? null;
          break;
        case "read":
          ret = (memories as any)[step.which](step.agentId);
          break;
        case "applyReview": {
          base = memories.reviewBase(step.agentId);
          if (step.mutateBetween) {
            // another writer changes a memory after the review read its base
            const own = peek(() => helper.list(step.agentId));
            if (own[0]) peek(() => helper.updateManual(step.agentId, own[0]!.id, `${own[0]!.text} changed`));
          }
          if (step.clearBetween) memories.clear(step.agentId);
          ret = memories.applyReview(step.agentId, base, step.operations, step.turnId);
          break;
        }
      }
    } catch (e) {
      threw = errorOf(e);
    }
    step.ret = plain(ret);
    step.threw = threw;
    step.log = log;
    for (const a of agents) remember(a);
    steps.push(step);
  }
  scenarios.push({ seed, limit, steps });
}

// ---- direct constants of the module ----
writeFileSync(join(out, "agent-memories.json"), JSON.stringify({ scenarios }));
const nSteps = scenarios.reduce((n, s) => n + s.steps.length, 0);
const nCalls = scenarios.reduce((n, s) => n + s.steps.reduce((m: number, st: any) => m + st.log.length, 0), 0);
console.log(`agent-memories.json: ${scenarios.length} scenarios, ${nSteps} steps, ${nCalls} logged calls`);
