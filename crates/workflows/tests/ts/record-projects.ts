// Records the project store (src/backend/projects/project-store.ts) on a REAL SQLite database into
// tests/fixtures/projects.json. Time is fixed through a patched Date; random ids are not used in results.
// Run: bun crates/workflows/tests/ts/record-projects.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";

type Any = any; // biome-ignore lint: recorder
const RealDate = Date;
let clock = RealDate.parse("2026-05-01T00:00:00.000Z");
class FakeDate extends RealDate {
  constructor(...args: Any[]) {
    if (args.length === 0) super(clock);
    else super(...(args as [Any]));
  }
  static now() {
    return clock;
  }
}
(globalThis as Any).Date = FakeDate;

const { CodeBotDatabase } = await import("../../../../src/backend/codebot-database");
const { ProjectStore } = await import("../../../../src/backend/projects/project-store");

const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
let seed = 777;
const rnd = () => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2 ** 32);
const pick = <T,>(l: readonly T[]): T => l[Math.floor(rnd() * l.length)] as T;
const root = mkdtempSync(join(tmpdir(), "projects-"));
const iso = (ms: number) => new RealDate(ms).toISOString();

const cases: Any[] = [];
for (let scenario = 0; scenario < 40; scenario++) {
  const db = new CodeBotDatabase(join(root, `s${scenario}`, "codebot.db"));
  await Effect.runPromise(db.initialize() as never);
  db.connection.exec("PRAGMA foreign_keys = OFF");
  const store = new ProjectStore({ database: db });
  const ops: Any[] = [];
  const results: Any[] = [];
  const ids = ["p1", "p2", "p3", "p4"];
  const threads = ["t1", "t2", "t3"];
  clock = RealDate.parse("2026-05-01T00:00:00.000Z");
  const project = (id: string, extra: Any = {}) => ({
    id, name: pick(["Alpha", "Beta", "é", "x".repeat(80), ""]), color: pick([null, "#aabbcc", "#112233"]), mainFolder: pick(["/work/a", "C:\\w\\b", "/é"]),
    additionalFolders: pick([[], ["/x"], ["/x", "/y"]]), accessLevel: pick(["strict", "normal", "edit", "open"]), defaultRuntime: null,
    replyRule: pick([null, "short", ""]), instructions: pick(["", "do things"]), agentIds: pick([[], ["a1"], ["a1", "a2"]]),
    agentWorkspaces: pick([{}, { a1: "/x" }]), ownerId: pick([null, "owner-1"]), createdAt: iso(clock), updatedAt: iso(clock), archivedAt: null, ...extra,
  });
  for (let i = 0; i < 45; i++) {
    clock += pick([0, 1000, 60_000]);
    const id = pick(ids);
    const nowMs = clock;
    const choice = pick(["create", "create", "createOp", "createdBy", "update", "update", "delete", "list", "get", "count", "chat", "setChat", "setChat", "forgetChats", "chatsWithoutThread", "badCreate"]);
    let op: Any;
    switch (choice) {
      case "create": op = { op: "create", project: project(id) }; break;
      case "createOp": op = { op: "create", project: project(id), operationId: pick(["op1", "op2"]) }; break;
      case "badCreate": op = { op: "create", project: project(id, pick([{ name: "x".repeat(81) }, { color: "red" }, { agentIds: Array.from({ length: 17 }, (_, k) => `a${k}`) }, { accessLevel: "wide" }, { additionalFolders: Array.from({ length: 33 }, (_, k) => `/f${k}`) }, { additionalFolders: [""] }, { mainFolder: "x".repeat(4097) }])) }; break;
      case "createdBy": op = { op: "createdBy", operationId: pick(["op1", "op2", "op3"]) }; break;
      case "update": op = { op: "update", id, change: pick([{ name: "Renamed" }, { archivedAt: iso(clock) }, { archivedAt: null }, { additionalFolders: ["/z"] }, { agentIds: ["a9"], agentWorkspaces: { a9: "/q" } }, { name: "y".repeat(81) }, { color: "nope" }, {}, { replyRule: null, instructions: "new" }]), nowMs }; break;
      case "delete": op = { op: "delete", id }; break;
      case "list": op = { op: "list" }; break;
      case "get": op = { op: "get", id }; break;
      case "count": op = { op: "count" }; break;
      case "chat": op = { op: "chat", threadId: pick(threads) }; break;
      case "setChat": op = { op: "setChat", threadId: pick(threads), change: pick([{ archived: true }, { pinned: true }, { pinned: false }, { unseenOutcome: "completed" }, { unseenOutcome: "failed" }, { unseenOutcome: null }, { archived: false, pinned: true }, {}]) }; break;
      case "forgetChats": op = { op: "forgetChats", threadIds: pick([[], ["t1"], ["t2", "t3"]]) }; break;
      default: op = { op: "chatsWithoutThread" };
    }
    if (op.nowMs === undefined) op.nowMs = nowMs;
    let result: Any;
    try {
      switch (op.op) {
        case "create": result = store.create(op.project, op.operationId); break;
        case "createdBy": result = store.createdBy(op.operationId); break;
        case "update": result = store.update(op.id, op.change); break;
        case "delete": result = store.delete(op.id); break;
        case "list": result = store.list(); break;
        case "get": result = store.get(op.id); break;
        case "count": result = store.count(); break;
        case "chat": result = store.chat(op.threadId); break;
        case "setChat": result = store.setChat(op.threadId, op.change); break;
        case "forgetChats": result = store.forgetChats(op.threadIds); break;
        default: result = store.chatsWithoutThread();
      }
    } catch (e) {
      result = { error: (e as Error).message };
    }
    ops.push(op);
    results.push(JSON.parse(JSON.stringify(result ?? null)));
  }
  cases.push({ name: `scenario ${scenario}`, method: "workflows:projects.scenario", params: { ops }, outcome: { result: results } });
  db.close();
}
writeFileSync(join(out, "projects.json"), `${JSON.stringify(cases)}\n`);
rmSync(root, { recursive: true, force: true });
const errs = cases.flatMap((x) => x.outcome.result).filter((r: Any) => r && typeof r === "object" && !Array.isArray(r) && Object.keys(r).length === 1 && r.error);
console.log(`projects ${cases.length}`, [...new Set(errs.map((e: Any) => e.error))]);
