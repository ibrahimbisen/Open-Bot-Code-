// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/cache-expiry.json from the REAL CacheExpiryCompaction with fake timers and a fake clock.
//   bun crates/runtime/tools/record-cache-expiry.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { CacheExpiryCompaction } from "../../../src/backend/agent/cache-expiry-compaction";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
let nowMs = 1_000_000;
Date.now = () => nowMs;
const timers = new Map<number, { due: number; fn: () => void }>();
let nextId = 1;
(globalThis as any).setTimeout = (fn: () => void, ms: number) => {
  const id = nextId++;
  timers.set(id, { due: nowMs + ms, fn });
  return { id, unref() {} };
};
(globalThis as any).clearTimeout = (t: any) => timers.delete(t.id);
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
const HOUR = 3_600_000;
const scenarios: any[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(seed * 17);
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  timers.clear();
  nowMs = 1_000_000;
  const log: any[] = [];
  const delayMs = r() < 0.3 ? pick([1000, 5000, 70_000]) : undefined;
  let enabled = true;
  const tokens: Record<string, number | null> = { t1: 250_000, t2: 100_000, t3: null };
  const c = new CacheExpiryCompaction({
    usedTokens: (id) => {
      log.push({ k: "used", id, ret: tokens[id] ?? null });
      return tokens[id] ?? null;
    },
    start: (agentId, threadId) => log.push({ k: "start", agentId, threadId, at: nowMs }),
    delayMs,
    enabled: () => {
      log.push({ k: "enabled", ret: enabled });
      return enabled;
    },
  });
  const ops: any[] = [];
  for (let n = 0; n < 14; n++) {
    const kind = pick(["idle", "idle", "idle", "cancel", "forget", "advance", "advance", "jump", "enable", "dispose"]);
    const agentId = pick(["a1", "a2"]);
    const threadId = pick(["t1", "t2", "t3"]);
    const mark = log.length;
    if (kind === "idle") {
      const ttlMs = pick([null, 30 * 60_000, HOUR, 2 * HOUR, 5 * HOUR]);
      c.idle(agentId, threadId, ttlMs);
      ops.push({ op: "idle", now: nowMs, agentId, threadId, ttlMs });
    } else if (kind === "cancel") {
      c.cancel(threadId);
      ops.push({ op: "cancel", threadId });
    } else if (kind === "forget") {
      c.forgetAgent(agentId);
      ops.push({ op: "forget", agentId });
    } else if (kind === "dispose") {
      c.dispose();
      ops.push({ op: "dispose" });
    } else if (kind === "enable") {
      enabled = r() < 0.5;
      ops.push({ op: "enable", enabled });
    } else {
      const target = nowMs + Math.floor(r() * (kind === "jump" ? 8 * HOUR : 2 * HOUR));
      if (kind === "advance") {
        for (;;) {
          let best: number | null = null;
          for (const [id, t] of timers) if (t.due <= target && (best === null || t.due < timers.get(best)!.due || (t.due === timers.get(best)!.due && id < best))) best = id;
          if (best === null) break;
          const t = timers.get(best)!;
          timers.delete(best);
          nowMs = Math.max(nowMs, t.due);
          t.fn();
        }
        nowMs = target;
      } else {
        // The clock jumps past the due times; the timers fire late, earliest first.
        nowMs = target;
        for (;;) {
          let best: number | null = null;
          for (const [id, t] of timers) if (t.due <= target && (best === null || t.due < timers.get(best)!.due || (t.due === timers.get(best)!.due && id < best))) best = id;
          if (best === null) break;
          const t = timers.get(best)!;
          timers.delete(best);
          t.fn();
        }
      }
      ops.push({ op: kind, target });
    }
    ops[ops.length - 1].log = log.slice(mark);
  }
  scenarios.push({ delayMs: delayMs ?? null, tokens, ops });
}
writeFileSync(join(out, "cache-expiry.json"), JSON.stringify({ scenarios }));
console.log("wrote cache-expiry.json", scenarios.reduce((n, s) => n + s.ops.reduce((m: number, o: any) => m + o.log.filter((l: any) => l.k === "start").length, 0), 0), "starts");
