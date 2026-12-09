// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/thread-registry.json: random operation sequences on the REAL ConversationRuntime thread
// binding methods (bind, load, unload, routine sessions), with every result. Run from the repo root:
//   bun crates/runtime/tools/record-thread-registry.ts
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

const clients: Record<string, { id: string }> = { c1: { id: "c1" }, c2: { id: "c2" }, c3: { id: "c3" } };
const idOf = (c: any) => (c ? c.id : null);
const EXT = ["e1", "e2", "e3", "e4", "e5"];
const AGENTS = ["a1", "a2", "a3"];
const PUBLIC = ["p1", "p2", undefined, undefined, ""];

const sequences: any[] = [];
for (let seed = 1; seed <= 140; seed++) {
  const r = rng(seed * 83);
  const runtime = new ConversationRuntime({} as never, () => {}, () => []);
  let bound = 0;
  runtime.threadBound = () => {
    bound += 1;
  };
  const steps: any[] = [];
  for (let i = 0; i < 22; i++) {
    const op = pick(r, ["bind", "bind", "unbind", "load", "load", "unload", "unloadClient", "unloadAgent", "clear", "routineRegister", "routineForget", "query", "query", "forgetSessions"]);
    const e = pick(r, EXT);
    const a = pick(r, AGENTS);
    const c = pick(r, Object.keys(clients));
    const p = pick(r, PUBLIC);
    const step: any = { op, e, a, c, p: p ?? null };
    switch (op) {
      case "bind": runtime.bindThread(e, a, p); break;
      case "unbind": runtime.unbindThread(e); break;
      case "load": runtime.markThreadLoaded(e, clients[c] as never); break;
      case "unload": runtime.unloadThread(e); break;
      case "unloadClient": runtime.unloadClientThreads(clients[c] as never); break;
      case "unloadAgent": runtime.unloadAgentThreads(a); break;
      case "clear": runtime.clearLoadedThreads(); break;
      case "routineRegister": runtime.registerRoutineSession(a, e); break;
      case "routineForget": runtime.forgetRoutineSession(e); break;
      case "forgetSessions": runtime.forgetAgent(a); break; // with no snapshots only the routine sessions change
      case "query": break;
    }
    const q = pick(r, ["p1", "p2", "p3"]);
    step.q = q;
    step.after = {
      agentFor: runtime.agentForThread(e) ?? null,
      history: runtime.historyScope(e, clients[c] as never),
      loadedFor: idOf(runtime.loadedClientFor(e)),
      openFor: idOf(runtime.openClientFor(e)),
      clientThreads: runtime.clientThreads(clients[c] as never),
      openAgent: runtime.openAgentThreads(a).map(([t, cl]) => [t, idOf(cl)]),
      routineSession: runtime.routineSession(a, q) ?? null,
      hasRoutine: runtime.hasRoutineSession(a),
      isRoutine: runtime.isRoutineSession(e),
    };
    steps.push(step);
  }
  sequences.push({ steps, bound });
}
writeFileSync(join(out, "thread-registry.json"), `${JSON.stringify(sequences)}\n`);
console.log(JSON.stringify({ sequences: sequences.length, nonNullHistory: sequences.flatMap((s) => s.steps).filter((s: any) => s.after.history).length, routine: sequences.flatMap((s) => s.steps).filter((s: any) => s.after.routineSession).length }));
