// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/delta-buffer.json: random traces of the real DeltaBuffer under a fake clock, with a scripted fake
// database (the outcome of every persist call is chosen by the trace and logged, so Rust can replay it). Run from the repo root:
//   bun crates/runtime/tools/record-delta-buffer.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { DeltaBuffer } from "../../../src/backend/agent/delta-buffer";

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
let thrown: string | null = null;
function advanceTo(target: number) {
  for (;;) {
    let best: number | null = null;
    for (const [id, t] of timers)
      if (
        t.due <= target &&
        (best === null || t.due < timers.get(best)!.due || (t.due === timers.get(best)!.due && id < best))
      )
        best = id;
    if (best === null) break;
    const t = timers.get(best)!;
    timers.delete(best);
    nowMs = Math.max(nowMs, t.due);
    try {
      t.fn();
    } catch (e: any) {
      thrown = String(e?.message ?? e);
    }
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

const storageError = (code: number) => Object.assign(new Error("sqlite"), { code: "ERR_SQLITE_ERROR", errcode: code });
const KINDS = ["ok", "ok", "ok", "ok", "ok", "ok", "ok", "storage", "storage", "other"] as const;
const digest = (text: string) => ({
  len: Buffer.byteLength(text, "utf8"),
  sha: new Bun.CryptoHasher("sha256").update(text).digest("hex").slice(0, 16),
});

const texts = ["a", "hello", "日本語", "é".repeat(100), "x".repeat(4000), "y".repeat(5000), "😀😀"];
const traces: any[] = [];
for (let seed = 1; seed <= 70; seed++) {
  const r = rng(seed * 101);
  timers.clear();
  nowMs = 1_700_000_000_000 + Math.floor(r() * 5000);
  let log: any[] = [];
  let revision = 0;
  const writeOf = (w: any) => ({
    snapshot: w.snapshot.id,
    messageId: w.messageId,
    eventType: w.eventType,
    detail: w.detail,
  });
  const failure = () => {
    const kind = pick(r, KINDS);
    if (kind === "ok") return null;
    return kind === "storage"
      ? { kind, error: storageError(pick(r, [5, 6, 10, 13, 266, 1034])) }
      : { kind, error: new Error("boom") };
  };
  const database = {
    reserveConversationRevision() {
      const f = failure();
      if (f) {
        log.push({ h: "reserve", out: f.kind });
        throw f.error;
      }
      log.push({ h: "reserve", out: ++revision });
      return revision;
    },
    persistStreamingMessage(w: any) {
      const f = failure();
      if (f) {
        log.push({ h: "one", write: writeOf(w), out: f.kind });
        throw f.error;
      }
      log.push({ h: "one", write: writeOf(w), out: ++revision });
      return revision;
    },
    persistStreamingMessages(ws: any[]) {
      const mode = r();
      if (mode < 0.12) {
        const f = { kind: r() < 0.7 ? "storage" : "other" };
        log.push({ h: "many", writes: ws.map(writeOf), out: { all: f.kind } });
        throw f.kind === "storage" ? storageError(pick(r, [5, 6, 10, 13])) : new Error("boom");
      }
      const items = ws.map(() => {
        const f = failure();
        return f ? { kind: f.kind, error: f.error } : { revision: ++revision };
      });
      log.push({
        h: "many",
        writes: ws.map(writeOf),
        out: { items: items.map((i: any) => ("error" in i ? i.kind : i.revision)) },
      });
      return items;
    },
  };
  const buffer = new DeltaBuffer({
    conversation: {
      ensureSnapshot: (agentId: string, threadId: string) => ({ id: `${agentId}/${threadId}`, revision: 0 }),
    } as never,
    database: database as never,
    hooks: { emit: (event: any) => log.push({ h: "emit", event: { ...event, delta: digest(event.delta) } }) },
  });
  const ops: any[] = [];
  for (let n = 0; n < 40; n++) {
    const k = r();
    const before = nowMs;
    let op: any;
    log = [];
    thrown = null;
    const run = (fn: () => void) => {
      try {
        fn();
      } catch (e: any) {
        thrown = String(e?.message ?? e);
      }
    };
    if (k < 0.55) {
      const thread = pick(r, ["t1", "t2"]);
      const turn = pick(r, ["u1", "u2"]);
      const message = pick(r, ["m1", "m2", "m3"]);
      op = {
        op: "buffer",
        text: Math.floor(r() * texts.length),
        delta: {
          agentId: pick(r, ["a1", "a2"]),
          externalThreadId: `ext-${thread}`,
          publicThreadId: thread,
          turnId: turn,
          messageId: message,
          createdAt: "2026-01-01T00:00:00.000Z",
        },
      };
      op.delta.text = texts[op.text];
      run(() => buffer.buffer(op.delta));
      delete op.delta.text;
    } else if (k < 0.62) {
      op = { op: "flush", key: pick(r, ["ext-t1:u1:m1", "ext-t1:u2:m2", "ext-t2:u1:m3", "ext-t2:u2:m1", "none"]) };
      run(() => buffer.flush(op.key));
    } else if (k < 0.66) {
      op = { op: "flushTurn", turnId: pick(r, ["u1", "u2"]) };
      run(() => buffer.flushTurn(op.turnId));
    } else if (k < 0.7) {
      op = { op: "saveAgent", agentId: pick(r, ["a1", "a2"]) };
      run(() => buffer.saveAgent(op.agentId));
    } else if (k < 0.72) {
      op = { op: "dispose" };
      buffer.dispose();
    } else {
      op = { op: "advance", to: nowMs + pick(r, [1, 50, 99, 100, 150, 400, 500, 1000, 5000]) };
      advanceTo(op.to);
    }
    ops.push({ ...op, before, now: nowMs, log, thrown });
  }
  traces.push({ seed, ops });
}
writeFileSync(join(out, "delta-buffer.json"), `${JSON.stringify({ texts, traces })}\n`);
const c: Record<string, number> = {};
for (const t of traces)
  for (const o of t.ops) {
    for (const e of o.log) c[e.h] = (c[e.h] ?? 0) + 1;
    if (o.thrown) c.thrown = (c.thrown ?? 0) + 1;
  }
console.log(JSON.stringify(c));
process.exit(0);
