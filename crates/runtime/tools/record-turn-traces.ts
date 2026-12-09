// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/turn-traces.json from the REAL TurnTraces and traceMessage, with a fake clock.
//   bun crates/runtime/tools/record-turn-traces.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { TurnTraces, traceMessage } from "../../../src/backend/agent/turn-traces";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
let nowMs = Date.parse("2026-01-01T00:00:00.000Z");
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
for (let seed = 1; seed <= 120; seed++) {
  const r = rng(seed * 13);
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  const traces = new TurnTraces();
  const ops: any[] = [];
  const turns = ["t1", "t2"];
  const items = ["i1", "i2", "i3", "", "x".repeat(129), "i4"];
  const str = () => pick(["", "ls -la", "  padded cmd  ", "Bearer abcdefghijklmnop1234567890", "y".repeat(700), "plain", "é→"]);
  for (let n = 0; n < 25; n++) {
    nowMs += Math.floor(r() * 1000);
    const turnId = pick(turns);
    const kind = pick(["begin", "observe", "observe", "observe", "observe", "has", "keep", "take-input", "bytes", "outcomes", "take", "drop"]);
    const itemId = pick(items);
    if (kind === "begin") {
      const startedAt = new Date().toISOString();
      traces.begin(turnId, startedAt);
      ops.push({ op: "begin", turnId, startedAt });
    } else if (kind === "observe") {
      const event: any = { completed: r() < 0.5 };
      if (r() < 0.3) event.failed = true;
      for (const k of ["text", "command", "error", "tool", "result", "activity"]) if (r() < 0.4) event[k] = str();
      if (r() < 0.3) event.recipientAgentIds = r() < 0.2 ? [] : ["a1", "a2"];
      if (r() < 0.4) event.targets = Array.from({ length: Math.floor(r() * 20) }, (_, i) => pick([`/p/${i}`, " /same ", "token=abcdefghijklmnop1234567890", ""]));
      const k = pick(["tool", "tool", "tool", "message", "thinking"]);
      const now = new Date().toISOString();
      traces.observe(turnId, itemId, k as never, event);
      ops.push({ op: "observe", turnId, itemId, kind: k, event, now });
    } else if (kind === "has") ops.push({ op: "has", turnId, itemId, ret: traces.hasStepInput(turnId, itemId) });
    else if (kind === "keep") {
      const parts: any = {};
      if (r() < 0.6) parts.input = str();
      if (r() < 0.3) parts.inputTruncated = true;
      if (r() < 0.4) parts.diffs = [{ path: "/a", diff: "+x" }];
      traces.keepStepInput(turnId, itemId, parts);
      ops.push({ op: "keep", turnId, itemId, parts });
    } else if (kind === "take-input") ops.push({ op: "takeInput", turnId, itemId, ret: traces.takeStepInput(turnId, itemId) });
    else if (kind === "bytes") {
      const bytes = Math.floor(r() * 100);
      traces.addDetailBytes(turnId, bytes);
      ops.push({ op: "bytes", turnId, bytes });
    } else if (kind === "outcomes") ops.push({ op: "outcomes", turnId, ret: [...traces.toolOutcomes(turnId).entries()] });
    else if (kind === "take") {
      const endedAt = new Date().toISOString();
      ops.push({ op: "take", turnId, endedAt, ret: traces.take(turnId, endedAt) });
    } else {
      traces.drop(turnId);
      ops.push({ op: "drop", turnId });
    }
  }
  // finish every open turn so the steps are compared
  for (const turnId of turns) {
    const endedAt = new Date().toISOString();
    ops.push({ op: "outcomes", turnId, ret: [...traces.toolOutcomes(turnId).entries()] });
    ops.push({ op: "take", turnId, endedAt, ret: traces.take(turnId, endedAt) });
  }
  scenarios.push(ops);
}
const types = ["commentary", "final", "question_prompt", "plan", "subagents", "memory-changes", undefined];
const messages: any[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(seed * 31);
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  const list = Array.from({ length: Math.floor(r() * 7) }, (_, i) => ({
    author: pick(["assistant", "assistant", "user"]),
    turnId: pick(["t1", "t2"]),
    itemType: pick(types),
    text: pick(["", "  ", "answer", "more"]) + i,
  })).map((m) => ({ ...m, text: r() < 0.4 ? " " : m.text }));
  messages.push({ messages: list, turnId: "t1", ret: (() => { const m = traceMessage(list as never, "t1"); return m ? list.indexOf(m as never) : null; })() });
}
writeFileSync(join(out, "turn-traces.json"), JSON.stringify({ scenarios, messages }));
console.log("wrote turn-traces.json");
