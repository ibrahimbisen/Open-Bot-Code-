// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/start-retry.json: random traces of the real RoutineStartRetry under a fake clock
// (Date.now / setTimeout / clearTimeout replaced in this process only). Run from the repo root:
//   bun crates/runtime/tools/record-start-retry.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { RoutineStartRetry } from "../../../src/backend/agent/routine-start-retry";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

let nowMs = 1_700_000_000_000;
let seq = 0;
const timers = new Map<number, { due: number; fn: () => void }>();
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = ms !== undefined && ms >= 1 && ms <= 2_147_483_647 ? ms : 1;
  const id = ++seq;
  timers.set(id, { due: nowMs + delay, fn });
  return { id, unref() {}, ref() {} };
};
(globalThis as any).clearTimeout = (h: any) => {
  if (h && typeof h === "object") timers.delete(h.id);
};
Date.now = () => nowMs;
function advanceTo(target: number) {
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
}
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
const DELIVERIES = ["d1", "d2", "d3", "d4"];
const AGENTS = ["a", "b"];
const PROVIDERS = ["codex", "claude"];

const traces: any[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(seed * 31);
  timers.clear();
  let log: any[] = [];
  const retry = new RoutineStartRetry({ retry: (deliveryId, agentId, provider) => log.push({ deliveryId, agentId, provider }) });
  const queries = () => [
    ...DELIVERIES.flatMap((d) => PROVIDERS.map((p) => retry.waiting(d, p as never))),
    ...AGENTS.map((a) => retry.agentWaits(a)),
  ];
  const ops: any[] = [];
  for (let n = 0; n < 40; n++) {
    const k = r();
    let op: any;
    let ret: any = null;
    log = [];
    const before = nowMs;
    if (k < 0.3) {
      op = { op: "schedule", deliveryId: pick(r, DELIVERIES), agentId: pick(r, AGENTS), provider: pick(r, PROVIDERS), repeatLast: r() < 0.4 };
      ret = retry.schedule(op.deliveryId, op.agentId, op.provider, op.repeatLast);
    } else if (k < 0.45) {
      op = { op: "providerResumed", provider: pick(r, PROVIDERS) };
      retry.providerResumed(op.provider);
    } else if (k < 0.52) {
      op = { op: "forget", deliveryId: pick(r, DELIVERIES) };
      retry.forget(op.deliveryId);
    } else if (k < 0.57) {
      op = { op: "forgetAgent", agentId: pick(r, AGENTS) };
      retry.forgetAgent(op.agentId);
    } else if (k < 0.59) {
      op = { op: "dispose" };
      retry.dispose();
    } else {
      op = { op: "advance", to: nowMs + pick(r, [1, 1000, 299_999, 300_000, 600_000, 900_000, 1_800_000, 3_600_000]) };
      advanceTo(op.to);
    }
    ops.push({ ...op, before, now: nowMs, ret, retries: log, queries: queries() });
  }
  traces.push({ seed, ops });
}
writeFileSync(join(out, "start-retry.json"), `${JSON.stringify({ traces })}\n`);
console.log(JSON.stringify({ traces: traces.length, retries: traces.reduce((n, t) => n + t.ops.reduce((m: number, o: any) => m + o.retries.length, 0), 0) }));
process.exit(0);
