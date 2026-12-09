// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/snapshot-cache.json from the REAL ConversationRuntime snapshot cache: how setSnapshot bounds a
// snapshot (last 100 completed messages, mailbox messages, per-snapshot byte limit) and which agents stay cached when the
// total byte limit is passed. Big texts are stored as {"$repeat": [unit, count]}. Run from the repo root:
//   bun crates/runtime/tools/record-snapshot-cache.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { ConversationRuntime } from "../../../src/backend/agent/conversation-runtime";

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

let clock = 1_000_000;
Date.now = () => clock;
const expand = (v: any): any => {
  if (Array.isArray(v)) return v.map(expand);
  if (v && typeof v === "object") {
    if (v.$repeat) return v.$repeat[0].repeat(v.$repeat[1]);
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, expand(x)]));
  }
  return v;
};
function runtimeFor(threadByAgent: (id: string) => string) {
  const store: any = { get: (id: string) => ({ threadId: threadByAgent(id) }), ownsThread: () => true, database: { connection: { isTransaction: false }, deletedConversationMessageIds: () => new Set(), changedConversationMessages: (_t: string, m: any[]) => m, persistConversationChanges: () => 1 } };
  return new ConversationRuntime(store, () => {}, () => []);
}

const SMALL = ["hello", "a longer line of text here", "x".repeat(200)];
function messageOf(r: () => number, i: number, big: boolean, activeTurn: string | null) {
  const m: any = { id: `m${i}`, author: pick(r, ["user", "assistant", "system"]), source: "x", status: "completed", createdAt: new Date(2026, 0, 1, 0, 0, Math.floor(i / 2)).toISOString(), text: big ? { $repeat: ["ab", 1_000_000 + Math.floor(r() * 500_000)] } : pick(r, SMALL) };
  if (activeTurn && r() < 0.15) m.turnId = activeTurn;
  if (activeTurn && r() < 0.05) m.status = "streaming";
  const k = r();
  if (k < 0.12) m.delivery = { status: pick(r, ["queued", "running", "succeeded", "failed"]), position: pick(r, [null, 2]) };
  else if (k < 0.2) m.exchange = { direction: pick(r, ["incoming", "outgoing"]), deliveries: [{ status: pick(r, ["queued", "starting", "succeeded"]), position: 1 }] };
  return m;
}

const bounding: any[] = [];
for (let seed = 1; seed <= 45; seed++) {
  const r = rng(seed * 97);
  const n = pick(r, [0, 1, 5, 40, 99, 101, 130, 230]);
  const activeTurn = r() < 0.4 ? "turnA" : null;
  const bigCount = r() < 0.12 ? 3 + Math.floor(r() * 6) : 0; // 3..8 messages of about 2 to 3 MB
  const bigAt = new Set(Array.from({ length: bigCount }, () => Math.floor(r() * Math.max(n, 1))));
  const snapshot = { agentId: "a1", threadId: "th1", activeTurnId: activeTurn, revision: 7, messages: Array.from({ length: n }, (_, i) => messageOf(r, i, bigAt.has(i), activeTurn)) };
  const runtime = runtimeFor(() => "th1");
  runtime.setSnapshot("a1", expand(snapshot));
  const kept = runtime.loadedSnapshot("a1");
  runtime.dispose();
  bounding.push({ snapshot, kept: kept ? kept.messages.map((m) => m.id) : null });
}

// the total limit: ten agents with snapshots of about 7 MB each are set one after the other
const total: any[] = [];
for (let seed = 1; seed <= 3; seed++) {
  const r = rng(seed * 131);
  const runtime = runtimeFor((id) => `th-${id}`);
  const steps: any[] = [];
  clock = 1_000_000;
  for (let i = 0; i < 11; i++) {
    const agent = pick(r, ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "a10"]);
    clock += 1000;
    const active = r() < 0.2 ? "turnA" : null;
    const bigMessages = 2 + Math.floor(r() * 3);
    const snapshot = {
      agentId: agent,
      threadId: `th-${agent}`,
      activeTurnId: active,
      revision: i,
      messages: Array.from({ length: bigMessages + 1 }, (_, j) => ({ id: `${agent}-m${j}`, author: "user", source: "x", status: "completed", createdAt: new Date(2026, 0, 1, 0, 0, j).toISOString(), ...(active && j === bigMessages ? { turnId: active } : {}), text: j < bigMessages ? { $repeat: ["ab", 1_800_000] } : "tail" })),
    };
    const read = r() < 0.3 ? pick(r, ["a1", "a2", "a3"]) : null;
    runtime.setSnapshot(agent, expand(snapshot));
    if (read) runtime.snapshot(read);
    const loaded = ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "a10"].filter((id) => runtime.loadedSnapshot(id) !== undefined).map((id) => [id, runtime.loadedSnapshot(id)!.messages.length]);
    steps.push({ clock, agent, snapshot, read, loaded });
  }
  runtime.dispose();
  total.push({ steps });
}
writeFileSync(join(out, "snapshot-cache.json"), `${JSON.stringify({ bounding, total })}\n`);
console.log(JSON.stringify({ bounding: bounding.length, trimmed: bounding.filter((b) => b.kept && b.kept.length < b.snapshot.messages.length).length, total: total.length, evictions: total.flatMap((t) => t.steps).filter((s: any) => s.loaded.length < 5).length }));
