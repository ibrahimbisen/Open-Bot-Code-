// Records the current-shape event encoders of the base adapters v4..v8 into
// crates/team/tests/fixtures/adapter-events-current.json. Run: NOPAD=1 MAX=40 bun crates/team/tests/ts/record-events-current.ts
import { join } from "node:path";
import { toWireAgentKeys } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import * as a4 from "../../../../packages/contracts/src/team-protocol/v4-base-adapter";
import * as a5 from "../../../../packages/contracts/src/team-protocol/v5-base-adapter";
import * as a6 from "../../../../packages/contracts/src/team-protocol/v6-base-adapter";
import * as a7 from "../../../../packages/contracts/src/team-protocol/v7-base-adapter";
import * as a8 from "../../../../packages/contracts/src/team-protocol/v8-base-adapter";
import { record, save, type FnTable } from "./adapter-lib";
import { FEATURE_SAMPLES } from "./adapter-samples-features";
import { T, type Sample } from "./adapter-samples";
import { S } from "./event-samples";

const X: Sample[] = [...S];
const ev = (value: any) => X.push({ id: `event ${value.type} #${X.length}`, method: "EVENT", path: "/event", kind: "res", status: 200, value });
const features = (path: RegExp) => FEATURE_SAMPLES.filter((s) => s.kind === "res" && s.status === 200 && s.method === "GET" && path.test(s.path)).map((s) => s.value as any);
for (const value of features(/\/conversation$/)) ev({ type: "conversation", snapshot: value });
for (const value of features(/\/conversation-page$/)) ev({ type: "conversation-page", page: value });
for (const value of features(/^\/v1\/agents\/usage$/).slice(0, 3)) ev({ type: "usage-changed", usage: value });
for (const value of features(/^\/v1\/agents$/)) ev({ type: "agents-changed", agents: value });
for (const value of features(/\/queue$/)) ev({ type: "queue-changed", snapshot: value });
const question = { id: "a", header: "H", question: "Q?", isSecret: false, multiSelect: true, options: [{ label: "L", description: "D" }] };
ev({ type: "prompt", requestId: "q1", agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [question, { ...question, id: "b", multiSelect: false }] });
const secret = { method: "otp", origin: "https://example.com", digits: 6, requiresReload: true };
const takeover = { requestId: "r1", agentId: "agent-1", threadId: "th1", turnId: "t1", tabId: "tab1" };
ev({ type: "browser-takeover-requested", request: { ...takeover, secret, reason: "sign-in-blocked", vaultSkip: "no-secret" } });
const state = { agentId: "agent-1", threadId: "th1", usage: { usedTokens: 10, windowTokens: 100, autoCompactAt: 0.5, nativeManaged: false, estimated: true, categories: [{ category: "tools", tokens: 3 }, { category: "future", tokens: 1, extra: 2 }] }, compaction: { id: "c1", startedAt: 5, status: "running", beforeTokens: 9, reason: "cacheExpiry" }, extra: 1 };
ev({
  type: "runtime-snapshot",
  snapshot: {
    agents: [{ id: "agent-1", name: "Bot", notifications: true, preview: "hi", updatedAt: T, avatarSeed: "seed:1", avatarHue: 30, avatarUrl: null }],
    activeTurns: [], work: [], latestMessages: [], attentionComplete: true,
    pendingPrompts: [{ requestId: "q1", agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [question] }],
    pendingApprovals: [],
    pendingBrowserTakeovers: [{ ...takeover, secret, reason: "sign-in-blocked", vaultSkip: "agent-script" }],
    failedTurns: [],
    contextStates: [state, { ...state, threadId: "th2", compaction: null, usage: null }],
    threadContextStates: [state],
    backgroundWork: [{ agentId: "agent-1", taskId: null, since: 5, extra: true }, { agentId: "agent-2", taskId: "t1", since: 6 }],
  },
});
ev({ type: "error", agentId: "agent-1", code: "boom", message: "failed", link: "https://example.com/help" });
ev({ type: "error", agentId: "agent-1", code: "boom", message: "failed", link: "http://example.com/help" });
ev({ type: "turn-progress", agentId: "agent-1", threadId: "th1", turnId: "t1", detail: "working", running: true, activity: "reading" });
ev({ type: "turn-completed", agentId: "agent-1", threadId: "th1", turnId: "t1", status: "completed", origin: "routine", quiet: true });

const table: FnTable = { toWire: (_s, v) => JSON.stringify(v), c: { req: {}, res: {} }, w: { req: {}, res: {} } };
const show = (r: unknown) => JSON.stringify(r);
const ALL = ["browserSignIn", "browserVaultSkip", "uiBlocks", "subagents", "promptMultiSelect", "videoGeneration", "contextUsage", "backgroundWork", "usageTertiary", "usageGroups", "usageReadFailed", "agentPendingRuntime", "memoryChanges", "queueHold", "queueHoldSignIn", "errorLink"];
const sets: Record<string, Record<string, boolean>> = {
  n: {}, tags: { preserveSemanticTags: true }, secrets: { preserveBrowserSecrets: true },
  all: { preserveBrowserSecrets: true, ...Object.fromEntries(ALL.map((k) => [k, true])) },
  allNoSignIn: { ...Object.fromEntries(ALL.map((k) => [k, true])), queueHoldSignIn: false },
};
for (const [n, adapter] of [[4, a4], [5, a5], [6, a6], [7, a7], [8, a8]] as const) {
  for (const [name, options] of Object.entries(sets)) {
    table.c.res[`v${n}.${name}`] = (_s, v) =>
      v === null || typeof v !== "object" || Array.isArray(v) ? "null" : show((adapter as any)[`encodeTeamProtocolV${n}BaseCurrentEvent`](v, options));
  }
}
void toWireAgentKeys;
const out = record(table, Number(process.env.MAX ?? 40), X);
save(join(import.meta.dir, "..", "fixtures", "adapter-events-current.json"), { samples: out.samples, cases: out.cases });
console.log("samples", out.samples.length, "cases", out.cases.length);
for (const failed of out.failedBases.slice(0, 40)) console.log("BASE FAILS", failed);
