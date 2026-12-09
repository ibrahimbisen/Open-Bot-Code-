// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/routine-timer.json: random traces of the real RoutineTimer under a fake clock
// (Date.now, performance.now, setTimeout, clearTimeout replaced in this process only). Run from the repo root:
//   bun crates/runtime/tools/record-routine-timer.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { RoutineTimer } from "../../../src/backend/routine-timer";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const START = 1_700_000_000_000;
const PERF_OFFSET = -1_699_999_990_000; // performance.now() = Date.now() + PERF_OFFSET (10 s of uptime at START)
let nowMs = START;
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
(globalThis as any).performance = { now: () => nowMs + PERF_OFFSET };
// `new Date()` without arguments must follow the fake clock too.
const RealDate = Date;
(globalThis as any).Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(nowMs);
    else super(...(args as [any]));
  }
  static now() {
    return nowMs;
  }
};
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
const iso = (ms: number) => new RealDate(ms).toISOString();

const traces: any[] = [];
for (let seed = 1; seed <= 70; seed++) {
  const r = rng(seed * 37);
  timers.clear();
  nowMs = START;
  const sourceCount = 1 + Math.floor(r() * 3);
  const dues: (string | null)[] = Array.from({ length: sourceCount }, () => null);
  const scripts: any[][] = Array.from({ length: sourceCount }, () => []);
  let running = true;
  let log: any[] = [];
  let timer: RoutineTimer;
  const sources = Array.from({ length: sourceCount }, (_, i) => ({
    nextDueAt: () => dues[i] ?? null,
    processDue: (now: Date, active: () => boolean) =>
      Effect.suspend(() => {
        log.push({ k: "process", i, now: now.getTime(), active: active() });
        for (const step of scripts[i]!) {
          if (step.s === "hold") timer.hold();
          else if (step.s === "release") timer.release();
          else if (step.s === "suspend") timer.suspend();
          else if (step.s === "resume") timer.resume();
          else if (step.s === "arm") timer.arm();
          else if (step.s === "active") log.push({ k: "active", i, v: active() });
          else if (step.s === "due") dues[i] = step.v;
          else if (step.s === "fail") return Effect.fail({ cause: new Error(step.v) });
        }
        return Effect.void;
      }),
  }));
  timer = new RoutineTimer(
    () => sources,
    () => running,
    (code, error) => log.push({ k: "error", code, message: (error as Error).message }),
  );
  const ops: any[] = [];
  for (let n = 0; n < 40; n++) {
    const k = r();
    let op: any;
    log = [];
    if (k < 0.2) {
      const i = Math.floor(r() * sourceCount);
      const v = r() < 0.2 ? null : iso(nowMs + Math.floor((r() - 0.3) * pick(r, [3000, 120_000, 3_600_000])));
      op = { op: "setDue", i, v };
      dues[i] = v;
    } else if (k < 0.32) {
      const i = Math.floor(r() * sourceCount);
      const steps: any[] = [];
      for (let q = Math.floor(r() * 3); q > 0; q--) {
        const kind = pick(r, ["hold", "release", "suspend", "resume", "arm", "active", "due", "fail", "active"]);
        steps.push(kind === "due" ? { s: "due", v: r() < 0.5 ? null : iso(nowMs + Math.floor(r() * 90_000)) } : kind === "fail" ? { s: "fail", v: `boom${n}` } : { s: kind });
      }
      op = { op: "setScript", i, steps };
      scripts[i] = steps;
    } else if (k < 0.4) {
      op = { op: "arm" };
      timer.arm();
    } else if (k < 0.45) {
      op = { op: "suspend" };
      timer.suspend();
    } else if (k < 0.5) {
      op = { op: "resume" };
      timer.resume();
    } else if (k < 0.55) {
      op = { op: "hold" };
      timer.hold();
    } else if (k < 0.6) {
      op = { op: "release" };
      timer.release();
    } else if (k < 0.63) {
      op = { op: "running", v: r() < 0.5 };
      running = op.v;
    } else if (k < 0.65) {
      op = { op: "dispose" };
      timer.dispose();
    } else {
      const to = nowMs + pick(r, [500, 1500, 5000, 30_000, 70_000, 200_000]) + Math.floor(r() * 500);
      op = { op: "advance", to };
      advanceTo(to);
    }
    ops.push({ ...op, now: nowMs, log, pending: timers.size ? Math.min(...[...timers.values()].map((t) => t.due)) : null, held: timer.held, next: timer.nextDueAt() });
  }
  traces.push({ sourceCount, start: START, perfOffset: PERF_OFFSET, ops });
}
writeFileSync(join(out, "routine-timer.json"), `${JSON.stringify(traces)}\n`);
console.log(JSON.stringify({ traces: traces.length, fires: traces.flatMap((t) => t.ops).filter((o) => o.log.some((l: any) => l.k === "process")).length, errors: traces.flatMap((t) => t.ops).filter((o) => o.log.some((l: any) => l.k === "error")).length }));
