// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/attention-approvals.json from the REAL AttentionRegistry, driven through its approval half
// only (surfaceApproval, surfaceLegacyApproval, awaitToolApproval, awaitPhoneFeedbackApproval, respondToApproval,
// respondToLocalAttention, answerGrantedRequests, clearApprovals and the queries) with logging fakes. Local handles are
// random UUIDs: they are renamed h1, h2, ... in the order they first show up.
// Run from the repo root:  bun crates/runtime/tools/record-attention-approvals.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Result } from "effect";
import { AttentionRegistry } from "../../../src/backend/agent/attention-registry";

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
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

const THREADS: Record<string, string> = { t1: "a1", t2: "a2", t3: "a1" };
const AGENTS = ["a1", "a2"];
const IDS: (string | number)[] = [1, 2, "r3", "4", 5];

const scenarios: any[] = [];
for (let seed = 1; seed <= 120; seed++) {
  const r = rng(seed * 977);
  let log: any[] = [];
  const record = (entry: any) => log.push(clone(entry));
  const world = {
    sandboxed: new Set<string>(),
    automated: new Set<string>(),
    confined: false,
    running: true,
    throwRespond: false,
    abort: false,
  };
  const labels = new Map<string, string>();
  const label = (uuid: string) => {
    if (!labels.has(uuid)) labels.set(uuid, `h${labels.size + 1}`);
    return labels.get(uuid) as string;
  };
  const relabel = (value: any): any => {
    const text = JSON.stringify(value ?? null);
    return JSON.parse(text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (m) => label(m)));
  };
  const clients: Record<string, any> = {};
  const clientOf = (name: string) =>
    (clients[name] ??= {
      respond: (requestId: any, reply: any) => {
        record({ k: "respond", client: name, requestId, reply, ret: world.throwRespond ? "throw" : "ok" });
        if (world.throwRespond) throw new Error("respond failed");
      },
      get running() {
        record({ k: "running", client: name, ret: world.running });
        return world.running;
      },
    });
  const registry = new AttentionRegistry({
    conversation: {
      agentForThread: (threadId: string) => {
        const ret = THREADS[threadId];
        record({ k: "agentForThread", threadId, ret: ret ?? null });
        return ret;
      },
      publicThreadId: (agentId: string, threadId: string) => {
        const ret = `pub-${threadId}`;
        record({ k: "publicThreadId", agentId, threadId, ret });
        return ret;
      },
      emitConversation: () => {},
      ensureSnapshot: () => ({}),
    },
    browser: { listTabs: () => [], toolCanUseTab: () => false, beginTakeover: () => Effect.void, endTakeover: () => {} },
    routines: {
      markNeedsAttention: (turnId: string | null) => record({ k: "markNeedsAttention", turnId }),
      markRunningForTurn: (turnId: string | null) => record({ k: "markRunningForTurn", turnId }),
      runsTurn: () => false,
    },
    approvalAutomation: {
      autoApproves: (agentId: string) => {
        const ret = world.automated.has(agentId);
        record({ k: "autoApproves", agentId, ret });
        return ret;
      },
      set: () => Effect.succeed({ defaultAutoApprove: false, autoApproveOverrides: {} }),
    },
    workspaceSandboxed: (agentId: string) => {
      const ret = world.sandboxed.has(agentId);
      record({ k: "workspaceSandboxed", agentId, ret });
      return ret;
    },
    confinedWritesAllowed: (agentId: string, paths: readonly string[]) => {
      record({ k: "confinedWritesAllowed", agentId, paths, ret: world.confined });
      return world.confined;
    },
    approvalChatThread: (agentId: string, threadId: string) => {
      const ret = `chat-${threadId}`;
      record({ k: "approvalChatThread", agentId, threadId, ret });
      return ret;
    },
    emit: (event: any) => record({ k: "emit", event }),
    emitError: (code: string, error: any, agentId?: string) => record({ k: "emitError", code, error: String(error?.message ?? error), agentId: agentId ?? null }),
    emitRuntimeSnapshot: () => record({ k: "emitRuntimeSnapshot" }),
  } as never);

  const settled: any[] = [];
  const awaiting = new Map<string, "tool" | "phone">();
  const request = (kind: string) => {
    const id = pick(r, IDS);
    const params: any = {};
    if (r() < 0.85) params.threadId = pick(r, ["t1", "t2", "t3", "tx", ""]);
    if (r() < 0.6) params.turnId = pick(r, ["turn-1", "turn-2", ""]);
    if (r() < 0.4) params.conversationId = pick(r, ["t1", "t2", "tx"]);
    if (r() < 0.6) params.command = pick(r, ["ls -la", ["git", "status"], ["a", 2], 7]);
    if (r() < 0.5) params.cwd = pick(r, ["/work", "", 5]);
    if (r() < 0.4) params.reason = "needs it";
    if (r() < 0.3) params.grantRoot = "/root";
    if (r() < 0.5) params.confinedWritePaths = pick(r, [["/a", "/b"], ["/a", 3], []]);
    if (kind === "permissions") params.permissions = pick(r, [{ fileSystem: { read: ["/r", 1], write: ["/w"] }, network: { enabled: true } }, { network: { enabled: false } }, {}]);
    return { id, params };
  };
  const ops: any[] = [];
  const count = 6 + Math.floor(r() * 9);
  for (let i = 0; i < count; i++) {
    const kind = pick(r, ["surface", "surface", "surface", "legacy", "await", "await", "respond", "respond", "respond", "local", "granted", "clear", "queries", "queries"] as const);
    world.sandboxed = new Set(AGENTS.filter(() => r() < 0.2));
    world.automated = new Set(AGENTS.filter(() => r() < 0.3));
    world.confined = r() < 0.3;
    world.running = r() < 0.7;
    world.throwRespond = false;
    log = [];
    settled.length = 0;
    let input: any = {};
    let result: any = null;
    let failure: any = null;
    let thrown: string | null = null;
    const clientName = pick(r, ["c1", "c2"]);
    try {
      if (kind === "surface") {
        const approvalKind = pick(r, ["command", "file-change", "permissions"] as const);
        const method = { command: "item/commandExecution/requestApproval", "file-change": "item/fileChange/requestApproval", permissions: "item/permissions/requestApproval" }[approvalKind];
        const req = { ...request(approvalKind), method };
        world.throwRespond = r() < 0.1;
        input = { client: clientName, request: req, kind: approvalKind };
        registry.surfaceApproval(clientOf(clientName) as never, req as never, approvalKind);
      } else if (kind === "legacy") {
        const method = pick(r, ["execCommandApproval", "applyPatchApproval"]);
        const req = { ...request("command"), method };
        world.throwRespond = r() < 0.1;
        input = { client: clientName, request: req };
        registry.surfaceLegacyApproval(clientOf(clientName) as never, req as never);
      } else if (kind === "await") {
        const id = pick(r, IDS);
        const agentId = pick(r, AGENTS);
        const aborted = r() < 0.15;
        const approval = { requestId: id, agentId, threadId: pick(r, ["pub-t1", "pub-t2"]), turnId: pick(r, ["turn-1", "turn-2"]), kind: "command", command: "ls", cwd: null, reason: null, grantRoot: null, permissions: null };
        const phone = r() < 0.3;
        const options = phone ? {} : { ...(r() < 0.3 ? { alwaysAsk: true } : {}), ...(r() < 0.3 ? { ownerOnly: true } : {}) };
        const req: any = { id, method: "tool", params: { threadId: "t1", turnId: pick(r, ["turn-1", "turn-2"]) } };
        if (aborted) req.signal = AbortSignal.abort();
        input = { client: clientName, request: { id, params: req.params }, aborted, approval, options, phone };
        awaiting.set(JSON.stringify(id), phone ? "phone" : "tool");
        const effect = phone ? registry.awaitPhoneFeedbackApproval(clientOf(clientName) as never, req as never, approval as never) : registry.awaitToolApproval(clientOf(clientName) as never, req as never, approval as never, options);
        void Effect.runPromise(effect as any).then((value: any) => settled.push({ requestId: id, kind: phone ? "phone" : "tool", value: clone(value) }));
      } else if (kind === "respond") {
        const requestId = pick(r, IDS);
        const decision = pick(r, ["accept", "decline", "accept"]);
        const responder = pick(r, [undefined, { owner: true }, { owner: false }, { owner: true, phone: { number: "+1" } }, { owner: false, phone: { number: "+2" } }] as const);
        input = { requestId, decision, responder: responder ?? null };
        const outcome: any = await Effect.runPromise(Effect.result(registry.respondToApproval({ requestId, decision } as never, responder as never)) as any);
        if (Result.isFailure(outcome)) failure = { kind: outcome.failure.cause?.constructor?.name, message: String(outcome.failure.cause?.message) };
      } else if (kind === "local") {
        const agentId = pick(r, AGENTS);
        const listed: any = relabel(registry.localAttention(agentId));
        const handles = (listed.approvals as any[]).map((a) => a.requestId);
        const wanted = handles.length && r() < 0.8 ? pick(r, handles) : "h-missing";
        const uuid = [...labels.entries()].find(([, name]) => name === wanted)?.[0] ?? "missing";
        const decision = pick(r, ["accept", "decline"] as const);
        input = { agentId, handle: wanted, decision };
        result = listed;
        const outcome: any = await Effect.runPromise(Effect.result(registry.respondToLocalAttention(agentId, { kind: "approval", requestId: uuid, decision } as never)) as any);
        if (Result.isFailure(outcome)) failure = { kind: outcome.failure.cause?.constructor?.name, message: String(outcome.failure.cause?.message) };
      } else if (kind === "granted") {
        world.throwRespond = r() < 0.15;
        registry.answerGrantedRequests();
      } else if (kind === "clear") {
        world.throwRespond = r() < 0.2;
        const target = r() < 0.5 ? clientName : undefined;
        input = { client: target ?? null };
        registry.clearApprovals(target ? (clientOf(target) as never) : undefined);
      } else {
        const requestId = pick(r, IDS);
        const agentId = pick(r, AGENTS);
        const threadId = pick(r, ["t1", "t2", "pub-t1"]);
        const turnId = pick(r, ["turn-1", "turn-2"]);
        input = { requestId, agentId, threadId, turnId };
        result = {
          agentIdForRequest: registry.agentIdForRequest(requestId) ?? null,
          pendingApproval: registry.pendingApproval(requestId) ?? null,
          hasAttentionFor: registry.hasAttentionFor(agentId),
          waitsFor: registry.waitsFor(agentId),
          hasAttentionForTurn: registry.hasAttentionForTurn(threadId, turnId),
          approvalExecutionThreadId: registry.approvalExecutionThreadId(requestId) ?? null,
          runtimeAttention: registry.runtimeAttention(),
        };
      }
    } catch (error) {
      thrown = String((error as Error).message);
    }
    await flush();
    ops.push({ kind, input: relabel(input), result: relabel(result), failure, thrown, settled: clone(settled), log: relabel(log) });
  }
  scenarios.push({ ops, awaiting: Object.fromEntries(awaiting) });
}

writeFileSync(join(out, "attention-approvals.json"), `${JSON.stringify({ scenarios })}\n`);
console.log("attention-approvals:", scenarios.length, "scenarios", scenarios.reduce((n, s) => n + s.ops.length, 0), "ops");
