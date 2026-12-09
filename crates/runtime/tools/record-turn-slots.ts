// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/turn-slots.json from the REAL TurnSlots with logging fakes.
//   bun crates/runtime/tools/record-turn-slots.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { TurnSlots } from "../../../src/backend/agent/turn-slots";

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
const scenarios: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed * 23);
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  const names = ["a", "b", "c", "d", "e", "\u{1f600}x", "￮"];
  const lanes = names.filter(() => r() < 0.7);
  const limit = pick([null, 0, 1, 2, 3]);
  const running = Object.fromEntries(names.map((n) => [n, r() < 0.3]));
  const waiting = Object.fromEntries(names.map((n) => [n, r() < 0.7]));
  const heads = Object.fromEntries(
    names.map((n) => [n, r() < 0.15 ? null : { createdAt: pick(["2026-01-01T00:00:00.000Z", "2026-01-01T00:00:01.000Z", "2026-01-01T00:00:00.000Z"]), sender: { kind: pick(["user", "user", "agent", "routine"]) } }]),
  );
  let log: any[] = [];
  const slots = new TurnSlots({
    limit: () => (log.push({ k: "limit" }), limit),
    lanes: () => (log.push({ k: "lanes" }), lanes),
    isRunning: (lane) => (log.push({ k: "running", lane }), running[lane]!),
    isWaiting: (lane) => (log.push({ k: "waiting", lane }), waiting[lane]!),
    head: (lane) => (log.push({ k: "head", lane }), heads[lane] as never),
  });
  const steps: any[] = [];
  for (let n = 0; n < 4; n++) {
    log = [];
    const kind = pick(["start", "round", "nested"]);
    const ids = Array.from({ length: 1 + Math.floor(r() * 3) }, () => pick(names));
    let results: boolean[];
    if (kind === "start") results = [slots.mayStart(ids[0]!)];
    else if (kind === "round") results = slots.round(() => ids.map((id) => slots.mayStart(id)));
    else results = slots.round(() => ids.map((id, i) => (i === 1 ? slots.round(() => slots.mayStart(id)) : slots.mayStart(id))));
    steps.push({ kind, ids, results, log });
  }
  scenarios.push({ limit, lanes, running, waiting, heads, steps });
}
writeFileSync(join(out, "turn-slots.json"), JSON.stringify({ scenarios }));
console.log("wrote turn-slots.json");
