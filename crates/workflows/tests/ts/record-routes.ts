// Records the webhook route store (src/backend/webhook-route-store.ts) on a REAL SQLite database into
// tests/fixtures/routes.json.
// Run: bun crates/workflows/tests/ts/record-routes.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { createRequire } from "node:module";

// randomUUID is made deterministic (the store calls it for route and receipt ids): 00000000-0000-4000-8000-000000000001, ...
const nodeCrypto = createRequire(import.meta.url)("node:crypto");
let uuidCounter = 0;
nodeCrypto.randomUUID = () => `00000000-0000-4000-8000-${String(++uuidCounter).padStart(12, "0")}`;
const { CodeBotDatabase } = await import("../../../../src/backend/codebot-database");
const { hasWebhookReceipt, insertWebhookReceipt, revokeRoutineWebhooks, WebhookRouteStore } = await import("../../../../src/backend/webhook-route-store");

type Any = any; // biome-ignore lint: recorder
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
let seed = 4242;
const rnd = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};
const pick = <T,>(list: readonly T[]): T => list[Math.floor(rnd() * list.length)] as T;
const root = mkdtempSync(join(tmpdir(), "routes-"));
const iso = (ms: number) => new Date(ms).toISOString();

const seedWorld = [
  ["agent", "a1", "r1", "route-1", "https://x/1", "sec-1"],
  ["agent", "a1", "r2", "route-2", null, "sec-2"],
  ["agent", "a2", "r3", "route-3", "https://x/3", "sec-3"],
  ["channel", "c1", "r4", "route-4", null, "sec-4"],
  ["channel", "c1", "r5", null, null, null],
] as const;

const cases: Any[] = [];
for (let scenario = 0; scenario < 40; scenario++) {
  const db = new CodeBotDatabase(join(root, `s${scenario}`, "codebot.db"));
  await Effect.runPromise(db.initialize() as never);
  const c = db.connection;
  c.exec("PRAGMA foreign_keys = OFF");
  const at = iso(Date.parse("2026-03-01T00:00:00.000Z"));
  for (const [kind, owner, routine, route, url, secret] of seedWorld) {
    if (kind === "agent") c.prepare("INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'n', 'i', 1, 'UTC', ?, ?, 0)").run(routine, owner, at, at);
    else c.prepare("INSERT INTO projection_channel_routines (routine_id, channel_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'n', 'i', 1, 'UTC', ?, ?, 0)").run(routine, owner, at, at);
    if (route) c.prepare(`INSERT INTO ${kind === "agent" ? "projection_routine_webhooks" : "projection_channel_routine_webhooks"} (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES (?, ?, NULL, '[]', ?, ?, ?, ?, 0)`).run(routine, route, secret, url, at, at);
  }
  for (const [node, kind] of [["n1", "webhook"], ["n2", "webhook"], ["n3", "schedule"]] as const) c.prepare("INSERT INTO workflow_triggers (workflow_id, node_id, kind, updated_at) VALUES ('w1', ?, ?, ?)").run(node, kind, at);
  c.prepare("INSERT INTO workflow_trigger_webhooks (workflow_id, node_id, route_id, secret_ciphertext, url, created_at, updated_at) VALUES ('w1', 'n1', 'route-wf1', 'sec-wf1', NULL, ?, ?)").run(at, at);
  uuidCounter = 0;
  const store = new WebhookRouteStore(db);

  const ops: Any[] = [];
  const results: Any[] = [];
  let clock = Date.parse("2026-03-10T00:00:00.000Z");
  const routeIds = ["route-1", "route-2", "route-3", "route-4", "route-wf1", "nope"];
  for (let i = 0; i < 60; i++) {
    clock += 1000 * (1 + Math.floor(rnd() * 3));
    const live = (store.list() as Any[]).map((r) => r.routeId);
    const anyRoute = () => pick([...live, ...routeIds]);
    const owner = pick([{ kind: "agent", id: "a1" }, { kind: "agent", id: "a2" }, { kind: "channel", id: "c1" }]);
    const kind = pick(["agent", "channel"] as const);
    const routineId = pick(["r1", "r2", "r3", "r4", "r5", "zz"]);
    const choice = pick(["find", "find", "list", "setUrl", "replaceRouteId", "rotateSecret", "hasWorkflowRoute", "rotateWorkflowSecret", "pendingRevocations", "clearRevocation", "listReceipts", "listReceipts", "revoke", "hasReceipt", "insertReceipt", "insertReceipt", "insertReceipt"]);
    const nowMs = clock;
    let op: Any;
    switch (choice) {
      case "find": op = { op: "find", routeId: anyRoute() }; break;
      case "list": op = { op: "list" }; break;
      case "setUrl": op = { op: "setUrl", routeId: anyRoute(), url: pick([null, "https://h/x", "https://h/y"]) }; break;
      case "replaceRouteId": op = { op: "replaceRouteId", routeId: anyRoute(), nowMs }; break;
      case "rotateSecret": op = { op: "rotateSecret", owner, routineId, secret: pick(["new-1", "new-2"]), nowMs }; break;
      case "hasWorkflowRoute": op = { op: "hasWorkflowRoute", workflowId: pick(["w1", "w2"]), nodeId: pick(["n1", "n2", "n3"]) }; break;
      case "rotateWorkflowSecret": op = { op: "rotateWorkflowSecret", workflowId: pick(["w1", "w2"]), nodeId: pick(["n1", "n2", "n3"]), secret: pick(["wf-a", "wf-b"]), nowMs }; break;
      case "pendingRevocations": op = { op: "pendingRevocations" }; break;
      case "clearRevocation": op = { op: "clearRevocation", routeId: anyRoute() }; break;
      case "listReceipts": op = { op: "listReceipts", ownerKind: kind, routineId, limit: 1 + Math.floor(rnd() * 4) }; break;
      case "revoke": op = { op: "revoke", ownerKind: kind, routineIds: [routineId, pick(["r1", "r4"])], forget: rnd() < 0.5, nowMs }; break;
      case "hasReceipt": op = { op: "hasReceipt", receipt: { ownerKind: kind, routineId, deliveryId: `delivery-${1 + Math.floor(rnd() * 4)}`, receivedAt: iso(nowMs + pick([0, 3 * 86_400_000, 9 * 86_400_000])) } }; break;
      default: op = { op: "insertReceipt", receipt: { ownerKind: kind, routineId, deliveryId: `delivery-${1 + Math.floor(rnd() * 4)}`, eventType: pick(["push", "ping"]), status: pick(["started", "ignored"]), reason: pick([null, "event-type", "filter", "inactive"]), runId: pick([null, "run-1"]), receivedAt: iso(nowMs + pick([0, 0, 8 * 86_400_000])) } };
    }
    let result: Any;
    try {
      switch (op.op) {
        case "find": result = store.find(op.routeId); break;
        case "list": result = store.list(); break;
        case "setUrl": result = store.setUrl(op.routeId, op.url); break;
        case "replaceRouteId": result = store.replaceRouteId(op.routeId, new Date(op.nowMs)); break;
        case "rotateSecret": result = store.rotateSecret(op.owner, op.routineId, op.secret, new Date(op.nowMs)); break;
        case "hasWorkflowRoute": result = store.hasWorkflowRoute(op.workflowId, op.nodeId); break;
        case "rotateWorkflowSecret": result = store.rotateWorkflowSecret(op.workflowId, op.nodeId, op.secret, new Date(op.nowMs)); break;
        case "pendingRevocations": result = store.pendingRevocations(); break;
        case "clearRevocation": result = store.clearRevocation(op.routeId); break;
        case "listReceipts": result = store.listReceipts(op.ownerKind, op.routineId, op.limit); break;
        case "revoke": result = revokeRoutineWebhooks(c, op.ownerKind, op.routineIds, { forget: op.forget }, new Date(op.nowMs)); break;
        case "hasReceipt": result = hasWebhookReceipt(c, op.receipt); break;
        default: result = insertWebhookReceipt(c, op.receipt);
      }
    } catch (e) {
      result = { error: (e as Error).message };
    }
    ops.push(op);
    results.push(JSON.parse(JSON.stringify(result ?? null)));
  }
  cases.push({ name: `scenario ${scenario}`, method: "workflows:routes.scenario", params: { ops }, outcome: { result: results } });
  db.close();
}
writeFileSync(join(out, "routes.json"), `${JSON.stringify(cases)}\n`);
rmSync(root, { recursive: true, force: true });
const errs = cases.flatMap((x) => x.outcome.result).filter((r: Any) => r && typeof r === "object" && !Array.isArray(r) && Object.keys(r).length === 1 && r.error);
console.log(`routes ${cases.length}`, [...new Set(errs.map((e: Any) => e.error))]);
