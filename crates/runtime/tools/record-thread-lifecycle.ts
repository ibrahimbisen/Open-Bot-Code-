// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Thread-lifecycle recorder (RT-C). Records tests/fixtures/thread-lifecycle.json from the REAL ThreadLifecycle (rotation and
// handoff part): buildProviderHandoff, rotatesSession, retireProviderSession, rotateProviderSession, dropRefusedProviderSession.
// Every call to its dependencies is logged in order with the answer, like the other recorders. Provider-thread start and the
// work-step files are replaced by logging stubs (they are the parts that other modules own).
// Run from the repo root:  bun crates/runtime/tools/record-thread-lifecycle.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { ThreadLifecycle } = await import("../../../src/backend/agent/thread-lifecycle");

const BASE = Date.parse("2026-02-01T10:00:00.000Z");
const iso = (i: number) => new Date(BASE + i * 1000).toISOString();
const row = (i: number, author: string, text: string, session: string | null, turnId: string | null) => ({
  message: { id: `m${String(i).padStart(3, "0")}`, author, source: author === "user" ? "user" : "agent", status: "completed", createdAt: iso(i), text, ...(turnId ? { turnId } : {}) },
  providerSessionId: session,
});
const plain = (v: any): any => {
  if (v === undefined) return null;
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [k, plain(x)]));
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).filter(([, x]) => typeof x !== "function").map(([k, x]) => [k, plain(x)]));
  return v;
};
let log: any[] = [];
const record = (k: string, a: any[], r?: any) => {
  const entry: any = { k, a: a.map(plain) };
  if (r !== undefined) entry.r = plain(r);
  log.push(entry);
};

interface Cfg {
  agents: any[];
  sessions: any[]; // listProviderSessions answer for every thread
  active?: Record<string, any>; // activeProviderSession by `${thread}|${provider}`
  rows: any[]; // history rows, oldest first
  reset?: string | null;
  earlier?: boolean;
  executionThreads?: string[];
  taskThreads?: string[];
  branchThreads?: string[];
  importedThreads?: string[];
  channelThreads?: string[];
  captures?: Record<string, Record<string, string> | null>; // by provider session id
  publicIds?: Record<string, string>;
  openClient?: boolean;
  workSteps?: string | null;
}

function build(cfg: Cfg) {
  const database: any = {
    userDataPath: "/tmp/obc-user-data",
    listProviderSessions: (thread: string) => (record("store.database.listProviderSessions", [thread], cfg.sessions), cfg.sessions),
    activeProviderSession: (thread: string, provider: string) => {
      const found = cfg.active?.[`${thread}|${provider}`] ?? null;
      record("store.database.activeProviderSession", [thread, provider], found);
      return found;
    },
    deactivateProviderSessions: (thread: string) => record("store.database.deactivateProviderSessions", [thread]),
    readAgentHistory: (agentId: string, threadId: string, sel: any) => {
      let list = [...cfg.rows].reverse();
      if (sel.acrossResets) {
        const page = { messages: cfg.earlier ? [list[0]] : [], resetMessageId: cfg.reset ?? null };
        record("store.database.readAgentHistory", [agentId, threadId, sel], page);
        return page;
      }
      if (sel.author) list = list.filter((r) => r.message.author === sel.author);
      if (sel.before) {
        const at = list.findIndex((r) => r.message.id === sel.before);
        list = at < 0 ? [] : list.slice(at + 1);
      }
      const page = { messages: list.slice(0, sel.limit), resetMessageId: cfg.reset ?? null };
      record("store.database.readAgentHistory", [agentId, threadId, sel], page);
      return page;
    },
  };
  const store: any = { database, list: () => (record("store.list", [], cfg.agents), cfg.agents), get: (id: string) => cfg.agents.find((a) => a.id === id) };
  const client = { provider: "codex", releaseThread: (ext: string, resumes: boolean) => (record("client.releaseThread", [ext, resumes]), Effect.void) };
  const conversation: any = {
    isExecutionThread: (t: string) => (record("conversation.isExecutionThread", [t], !!cfg.executionThreads?.includes(t)), !!cfg.executionThreads?.includes(t)),
    isTaskThread: (t: string) => (record("conversation.isTaskThread", [t], !!cfg.taskThreads?.includes(t)), !!cfg.taskThreads?.includes(t)),
    publicThreadId: (agent: string, ext: string) => {
      const id = cfg.publicIds?.[ext] ?? ext;
      record("conversation.publicThreadId", [agent, ext], id);
      return id;
    },
    openClientFor: (ext: string) => {
      record("conversation.openClientFor", [ext], cfg.openClient === false ? null : { $client: "c1" });
      return cfg.openClient === false ? undefined : client;
    },
    loadedClientFor: (ext: string) => (record("conversation.loadedClientFor", [ext], null), undefined),
    unbindThread: (ext: string) => record("conversation.unbindThread", [ext]),
    unloadThread: (ext: string) => record("conversation.unloadThread", [ext]),
  };
  const compaction: any = { forgetThread: (ext: string) => (record("compaction.forgetThread", [ext]), Effect.void) };
  const hooks: any = {
    logRecovery: (a: string, p: string, o: string) => record("hooks.logRecovery", [a, p, o]),
    logReleaseFailure: (p: string) => record("hooks.logReleaseFailure", [p]),
    reportMcpDrops: () => {},
    logHandoffReadFailure: (p: string) => record("hooks.logHandoffReadFailure", [p]),
  };
  const flag = (name: string, list?: string[]) => (t: string) => {
    const on = !!list?.includes(t);
    record(`options.${name}`, [t], on);
    return on;
  };
  const lifecycle: any = new ThreadLifecycle({
    store,
    mailbox: {} as any,
    conversation,
    memories: {} as any,
    compaction,
    hooks,
    channelThread: flag("channelThread", cfg.channelThreads),
    branchThread: flag("branchThread", cfg.branchThreads),
    importedHistory: flag("importedHistory", cfg.importedThreads),
  } as any);
  // the parts that other modules own: replaced by logging stubs
  lifecycle.capturedWorkSteps = (session: any) => {
    const captured = cfg.captures?.[session.id] ?? null;
    record("threads.capturedWorkSteps", [session], captured === null ? null : new Map(Object.entries(captured)));
    return Effect.succeed(captured === null ? null : new Map(Object.entries(captured)));
  };
  lifecycle.readWorkSteps = (session: any) => {
    record("threads.readWorkSteps", [session], cfg.workSteps ?? null);
    return Effect.succeed(cfg.workSteps ?? null);
  };
  lifecycle.saveWorkSteps = (session: any, text: string) => {
    record("threads.saveWorkSteps", [session, text]);
    return Effect.void;
  };
  lifecycle.startProviderThread = (agent: any, c: any, publicThreadId: string) => {
    record("threads.startProviderThread", [agent, publicThreadId], "ext-new");
    return Effect.succeed("ext-new");
  };
  return lifecycle;
}

const agent = { id: "a1", name: "Mia", threadId: "pub-a1", provider: "codex", model: "m1", workspacePath: "/work" };
const other = { id: "a2", name: "Noah", threadId: "pub-a2", provider: "claude", model: "m2", workspacePath: "/work" };
const s1 = { id: "s1", provider: "codex", externalSessionId: "ext-1", state: "active" };
const s2 = { id: "s2", provider: "claude", externalSessionId: "ext-2", state: "retired" };
const rows = [
  row(1, "user", "Please fix the login bug.", "s1", "t1"),
  row(2, "assistant", "Fixed it in auth.ts.", "s1", "t1"),
  row(3, "user", "Add a test.", "s2", "t2"),
  row(4, "assistant", "Added tests/login.test.ts.", "s2", "t2"),
  row(5, "user", "Thanks.", "s1", null),
  row(6, "assistant", "Done.", "s9", "t3"),
];
const base: Cfg = { agents: [agent, other], sessions: [s1, s2], rows, publicIds: { "ext-1": "pub-a1", "ext-2": "pub-a2" } };

type Op = { op: "handoff"; agent: string; thread: string } | { op: "rotates"; agent: string; ext: string } | { op: "retire"; agent: string; ext: string } | { op: "rotate"; agent: string; ext: string } | { op: "drop"; agent: string; ext: string };
const scenarios: { name: string; cfg: Cfg; ops: Op[] }[] = [];
const add = (name: string, cfg: Cfg, ops: Op[]) => scenarios.push({ name, cfg, ops });

add("handoff-execution-thread", { ...base, executionThreads: ["exec-1"] }, [{ op: "handoff", agent: "a1", thread: "exec-1" }]);
add("handoff-no-sessions", { ...base, sessions: [] }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("handoff-sessions-and-steps", { ...base, captures: { s1: { t1: "Ran tests; 3 passed." }, s2: { t2: "Edited tests." } } }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("handoff-capture-unavailable", { ...base, captures: { s1: null, s2: { t2: "" } } }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("handoff-earlier-chat", { ...base, reset: "m003", earlier: true }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("handoff-branch", { ...base, sessions: [], executionThreads: ["task-1"], taskThreads: ["task-1"], branchThreads: ["task-1"] }, [{ op: "handoff", agent: "a1", thread: "task-1" }]);
add("handoff-task-thread-no-branch", { ...base, sessions: [], executionThreads: ["task-2"], taskThreads: ["task-2"] }, [{ op: "handoff", agent: "a1", thread: "task-2" }]);
add("handoff-imported", { ...base, sessions: [], importedThreads: ["pub-a1"] }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("handoff-empty-history", { ...base, rows: [], reset: "m000", earlier: true }, [{ op: "handoff", agent: "a1", thread: "pub-a1" }]);
add("rotates", { ...base, active: { "pub-a1|codex": s1 }, channelThreads: ["chan-1"], publicIds: { "ext-1": "pub-a1", "ext-ch": "chan-1" } }, [
  { op: "rotates", agent: "a1", ext: "ext-1" },
  { op: "rotates", agent: "a1", ext: "ext-other" },
  { op: "rotates", agent: "zz", ext: "ext-1" },
  { op: "rotates", agent: "a1", ext: "ext-ch" },
]);
add("retire", { ...base, active: { "pub-a1|codex": s1 } }, [{ op: "retire", agent: "a1", ext: "ext-1" }, { op: "retire", agent: "a1", ext: "ext-zzz" }]);
add("rotate-saves-steps", { ...base, active: { "pub-a1|codex": s1 }, workSteps: '{"t1":"Ran tests"}' }, [{ op: "rotate", agent: "a1", ext: "ext-1" }]);
add("rotate-no-steps", { ...base, active: { "pub-a1|codex": s1 }, workSteps: null, openClient: false }, [{ op: "rotate", agent: "a1", ext: "ext-1" }]);
add("rotate-not-active", { ...base, active: {} }, [{ op: "rotate", agent: "a1", ext: "ext-1" }, { op: "rotate", agent: "zz", ext: "ext-1" }, { op: "rotate", agent: "a2", ext: "ext-2" }]);
add("drop-refused", { ...base, active: { "pub-a1|codex": s1 } }, [{ op: "drop", agent: "a1", ext: "ext-1" }, { op: "drop", agent: "zz", ext: "ext-1" }]);

const result: any[] = [];
let failures = 0;
for (const s of scenarios) {
  const lifecycle = build(s.cfg);
  const ops: any[] = [];
  for (const op of s.ops) {
    log = [];
    let value: any = null;
    let error: string | null = null;
    try {
      if (op.op === "handoff") value = await Effect.runPromise(lifecycle.buildProviderHandoff(op.agent, op.thread));
      else if (op.op === "rotates") value = lifecycle.rotatesSession(op.agent, op.ext);
      else if (op.op === "retire") lifecycle.retireProviderSession(s.cfg.agents.find((a) => a.id === op.agent) ?? agent, op.ext);
      else if (op.op === "rotate") value = await Effect.runPromise(lifecycle.rotateProviderSession(op.agent, { provider: "codex", releaseThread: () => Effect.void }, op.ext));
      else if (op.op === "drop") await Effect.runPromise(lifecycle.dropRefusedProviderSession(op.agent, op.ext));
    } catch (e: any) {
      error = String(e?.message ?? e);
      failures++;
      console.error(`scenario ${s.name} op ${op.op} failed: ${error}`);
    }
    ops.push({ op, calls: log, result: value === undefined ? null : value, error });
  }
  result.push({ name: s.name, cfg: { agents: s.cfg.agents, hasOpenClient: s.cfg.openClient !== false }, ops });
}
writeFileSync(join(out, "thread-lifecycle.json"), JSON.stringify({ scenarios: result }));
console.log(`wrote thread-lifecycle.json ${result.length} scenarios, ${result.reduce((n, s) => n + s.ops.reduce((m: number, o: any) => m + o.calls.length, 0), 0)} calls, ${failures} failures`);
