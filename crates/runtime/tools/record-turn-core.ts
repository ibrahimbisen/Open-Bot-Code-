// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/turn-core.json from the REAL TurnLifecycle: continuesAfterProviderExit (which runs #planContinues
// and #mayContinue) with logging fakes for the mailbox, the attention registry, the plan continuation and the hooks,
// and isStreamingDelta. Run from the repo root:  bun crates/runtime/tools/record-turn-core.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { isStreamingDelta, TurnLifecycle } from "../../../src/backend/agent/turn-lifecycle";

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

const scenarios: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed * 7);
  let log: any[] = [];
  const bool = (p: number) => r() < p;
  const cfg = { limit: pick(r, [0, 5, 5, 5, 2]), stopped: bool(0.15), openWait: bool(0.15), attention: bool(0.15), queued: bool(0.15), answers: bool(0.5) };
  const contexts = Array.from({ length: Math.floor(r() * 4) }, (_, i) => {
    const kind = pick(r, ["user", "user", "agent", "routine", "system"]);
    const delivery: any = { id: `d${seed}-${i}`, messageId: `m${i}`, text: "hello", sender: kind === "agent" ? { kind, agentId: bool(0.5) ? "a1" : "other" } : { kind } };
    return { delivery, managedAttachments: [], ...(bool(0.1) ? { channelId: "ch" } : {}) };
  });
  const missing = new Set(contexts.filter(() => bool(0.1)).map((c) => c.delivery.id));
  const mailbox: any = {
    useTaskRunsInProvider: () => {},
    getDelivery: (id: string) => {
      const ret = missing.has(id) ? null : (contexts.find((c) => c.delivery.id === id) ?? null);
      log.push({ k: "getDelivery", id, ret });
      return ret;
    },
    answersRequestOf: (agentId: string, messageId: string) => {
      log.push({ k: "answers", agentId, messageId, ret: cfg.answers });
      return cfg.answers;
    },
    laneQueuedIds: (agentId: string, taskId: string | null) => {
      log.push({ k: "queued", agentId, taskId, ret: cfg.queued });
      return cfg.queued ? ["q1"] : [];
    },
  };
  const hooks: any = {
    turnStopped: (agentId: string, taskId: string | null, turnId: string) => {
      log.push({ k: "stopped", agentId, taskId, turnId, ret: cfg.stopped });
      return cfg.stopped;
    },
    hasOpenWait: (agentId: string, ids: string[]) => {
      log.push({ k: "openWait", agentId, ids, ret: cfg.openWait });
      return cfg.openWait;
    },
  };
  const attention: any = {
    hasAttentionFor: (agentId: string) => {
      log.push({ k: "attention", agentId, ret: cfg.attention });
      return cfg.attention;
    },
  };
  const planContinuation: any = {
    get limit() {
      log.push({ k: "limit", ret: cfg.limit });
      return cfg.limit;
    },
  };
  const lifecycle = new TurnLifecycle({ store: {}, mailbox, mailboxSync: {}, conversation: {}, providers: {}, memories: {}, instructions: {}, attention, browser: {}, compaction: {}, images: {}, deltas: {}, usageLimits: {}, planContinuation, hooks } as never);
  const ids = [...contexts.map((c) => c.delivery.id), ...(bool(0.1) ? ["unknown"] : [])];
  const result = lifecycle.continuesAfterProviderExit("a1", `turn-${seed}`, ids);
  scenarios.push({ agentId: "a1", turnId: `turn-${seed}`, ids, result, log });
}

const methods = ["item/reasoning/summaryTextDelta", "item/reasoning/textDelta", "item/reasoning/summaryPartAdded", "item/agentMessage/delta", "item/completed", "turn/started", "item/agentMessage/deltaX", ""];
const deltas = methods.map((method) => ({ method, result: isStreamingDelta(method) }));
writeFileSync(join(out, "turn-core.json"), JSON.stringify({ scenarios, deltas }));
console.log("wrote turn-core.json", scenarios.length, scenarios.filter((s) => s.result).length, "continue");
