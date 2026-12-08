// Records the workflow run store (src/backend/workflows/workflow-run-store.ts) on a REAL SQLite database into
// tests/fixtures/runstore.json: random operation sequences (start run, add/settle step, receipts, outputs, queries).
// Run: bun crates/workflows/tests/ts/record-runstore.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { CodeBotDatabase } from "../../../../src/backend/codebot-database";
import { publicRun, publicStep, WorkflowRunStore } from "../../../../src/backend/workflows/workflow-run-store";

type Any = any; // biome-ignore lint: recorder
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
let seed = 987;
const rnd = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};
const pick = <T,>(list: readonly T[]): T => list[Math.floor(rnd() * list.length)] as T;
const root = mkdtempSync(join(tmpdir(), "runstore-"));

const cases: Any[] = [];
for (let scenario = 0; scenario < 40; scenario++) {
  const db = new CodeBotDatabase(join(root, `s${scenario}`, "codebot.db"));
  await Effect.runPromise(db.initialize() as never);
  db.connection.exec("PRAGMA foreign_keys = OFF"); // the output table points at a messaging connection that is not part of this scenario
  let counter = 0;
  const store = new WorkflowRunStore({ database: db, createId: () => `id-${++counter}` });
  const ops: Any[] = [];
  const results: Any[] = [];
  const workflows = ["w1", "w2"];
  const nodes = ["n1", "n2", "n3"];
  const runs: Array<{ id: string; workflowId: string }> = [];
  const steps: Array<{ id: string; workflowId: string; runId: string | null; nodeId: string }> = [];
  let clock = Date.parse("2026-02-01T00:00:00.000Z");
  const iso = (ms: number) => new Date(ms).toISOString();
  const create = (id: string) => db.connection.prepare("INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES (?, ?, ?, ?, ?)").run(id, id, 0, iso(clock), iso(clock));
  for (const w of workflows) {
    ops.push({ op: "createWorkflow", workflowId: w });
    create(w);
    results.push(null);
  }
  const graph = { nodes: [{ id: "n1", kind: "trigger", at: { x: 0, y: 0 }, fields: {} }], edges: [], strokes: [] };
  for (let i = 0; i < 70; i++) {
    clock += pick([0, 0, 1000, 5000, 86_400_000]);
    const nowMs = clock;
    const now = new Date(nowMs);
    const w = pick(workflows);
    const sameWorkflowRuns = runs.filter((r) => r.workflowId === w);
    const anyStep = steps.length ? pick(steps) : null;
    const anyRun = runs.length ? pick(runs) : null;
    const choices = ["startRun", "startRun", "addStep", "addStep", "addStep", "settleStep", "settleStep", "setRunStatus", "reopenRun", "awaitApproval", "attachDelivery", "replaceDelivery", "attachTurn", "keepAgentAnswer", "recordUsedSettings", "addOutput", "claimOutput", "endOutput", "addWebhookReceipt", "hasWebhookReceipt", "query", "query", "query", "query", "query"];
    let choice = pick(choices);
    if (choice === "addOutput" && !steps.length) choice = "addStep";
    let op: Any;
    switch (choice) {
      case "startRun":
        op = { op: "startRun", nowMs, input: { workflowId: rnd() < 0.05 ? "missing" : w, triggerNodeId: pick([null, "n1"]), fromNodeId: pick([null, "n2"]), source: pick(["manual", "schedule", "webhook"]), scheduledFor: pick([null, iso(nowMs)]), idempotencyKey: `k${Math.floor(rnd() * 6)}`, revision: 1 + Math.floor(rnd() * 3), graph, payload: pick([null, "{\"a\":1}"]) } };
        break;
      case "addStep": {
        const run = sameWorkflowRuns.length && rnd() < 0.7 ? pick(sameWorkflowRuns) : null;
        const nodeId = pick(nodes);
        const reused = run && rnd() < 0.2;
        const status = pick(["running", "running", "approval", "done", "failed", "stopped", "skipped"]);
        op = { op: "addStep", nowMs, input: { workflowId: w, runId: run?.id ?? null, nodeId, kind: pick(["llm", "agent", "image", "condition", "output"]), requestId: reused ? `${run?.id}:${nodeId}:reused` : `req-${Math.floor(rnd() * 12)}`, agentId: pick([null, "agent-1"]), status, input: pick(["", "in", "é"]), ...(rnd() < 0.5 ? { settings: { model: "m", count: 2 } } : {}), ...(rnd() < 0.3 ? { sources: [{ from: "n1", type: "text", stepId: null, attachmentId: null }] } : {}), ...(rnd() < 0.5 ? { output: pick(["out", "att-1", ""]) } : {}), ...(rnd() < 0.3 ? { branch: pick(["yes", "no"]) } : {}), ...(rnd() < 0.2 ? { error: "bad" } : {}) } };
        break;
      }
      case "settleStep":
        op = { op: "settleStep", nowMs, stepId: anyStep?.id ?? "none", end: { status: pick(["done", "failed", "stopped", "skipped"]), ...(rnd() < 0.7 ? { output: pick(["o1", "att-9"]) } : {}), ...(rnd() < 0.3 ? { branch: pick(["yes", "no"]) } : {}), ...(rnd() < 0.3 ? { error: "e" } : {}) } };
        break;
      case "setRunStatus":
        op = { op: "setRunStatus", nowMs, runId: anyRun?.id ?? "none", status: pick(["running", "approval", "stopping", "done", "failed", "stopped"]), error: pick([null, "err"]) };
        break;
      case "reopenRun":
        op = { op: "reopenRun", nowMs, runId: anyRun?.id ?? "none" };
        break;
      case "awaitApproval":
        op = { op: "awaitApproval", nowMs, stepId: anyStep?.id ?? "none" };
        break;
      case "attachDelivery":
        op = { op: "attachDelivery", nowMs, stepId: anyStep?.id ?? "none", deliveryId: `d${Math.floor(rnd() * 3)}` };
        break;
      case "replaceDelivery":
        op = { op: "replaceDelivery", nowMs, stepId: anyStep?.id ?? "none", deliveryId: `d${Math.floor(rnd() * 3)}`, nextDeliveryId: `d${Math.floor(rnd() * 3)}` };
        break;
      case "attachTurn":
        op = { op: "attachTurn", nowMs, stepId: anyStep?.id ?? "none", turnId: `t${Math.floor(rnd() * 2)}` };
        break;
      case "keepAgentAnswer":
        op = { op: "keepAgentAnswer", nowMs, stepId: anyStep?.id ?? "none", deliveryId: `d${Math.floor(rnd() * 3)}`, output: "kept" };
        break;
      case "recordUsedSettings":
        op = { op: "recordUsedSettings", stepId: anyStep?.id ?? "none", used: { model: "used", extra: 1 } };
        break;
      case "addOutput":
        op = { op: "addOutput", nowMs, output: { stepId: anyStep?.id ?? "none", connectionId: "c", placeId: "p", text: pick(["hi", "yo"]) } };
        break;
      case "claimOutput":
        op = { op: "claimOutput", nowMs, stepId: anyStep?.id ?? "none" };
        break;
      case "endOutput":
        op = { op: "endOutput", nowMs, stepId: anyStep?.id ?? "none", status: pick(["sent", "failed", "uncertain"]), reason: pick([null, "why"]) };
        break;
      case "addWebhookReceipt":
        op = { op: "addWebhookReceipt", receipt: { workflowId: w, nodeId: pick(nodes), deliveryId: `dl${Math.floor(rnd() * 3)}`, status: pick(["started", "ignored"]), reason: pick([null, "busy", "refused"]), runId: null, receivedAt: iso(nowMs) } };
        break;
      case "hasWebhookReceipt":
        op = { op: "hasWebhookReceipt", receipt: { workflowId: w, nodeId: pick(nodes), deliveryId: `dl${Math.floor(rnd() * 3)}`, receivedAt: iso(nowMs + pick([0, 86_400_000, 8 * 86_400_000])) } };
        break;
      default:
        op = { op: pick(["run", "steps", "step", "earlierAttempts", "runningAgentStep", "openSteps", "latestDone", "latestSettled", "mediaOutputs", "handoffSource", "output", "page", "page", "page"]), workflowId: w, runId: anyRun?.id ?? "none", stepId: anyStep?.id ?? "none", deliveryId: `d${Math.floor(rnd() * 3)}`, limit: 1 + Math.floor(rnd() * 3), before: undefined as string | undefined };
        if (op.op === "page" && rnd() < 0.5 && runs.length) {
          const r = store.run(pick(runs).id);
          if (r) op.before = rnd() < 0.8 ? `${r.startedAt}|${r.id}` : r.startedAt;
        }
        if (op.op === "earlierAttempts") op.limit = 1 + Math.floor(rnd() * 4);
    }
    let result: Any;
    const at = new Date(op.nowMs ?? 0);
    try {
      switch (op.op) {
        case "startRun": {
          const r = store.startRun(op.input, at);
          if (r.created) runs.push({ id: r.run.id, workflowId: op.input.workflowId });
          result = r;
          break;
        }
        case "addStep": {
          const s = store.addStep(op.input, at);
          if (!steps.some((x) => x.id === s.id)) steps.push({ id: s.id, workflowId: s.workflowId, runId: s.runId, nodeId: s.nodeId });
          result = s;
          break;
        }
        case "settleStep": result = store.settleStep(op.stepId, op.end, at); break;
        case "setRunStatus": result = store.setRunStatus(op.runId, op.status, op.error, at); break;
        case "reopenRun": result = store.reopenRun(op.runId, at); break;
        case "awaitApproval": result = store.awaitApproval(op.stepId, at); break;
        case "attachDelivery": result = store.attachDelivery(op.stepId, op.deliveryId, at); break;
        case "replaceDelivery": result = store.replaceDelivery(op.stepId, op.deliveryId, op.nextDeliveryId, at); break;
        case "attachTurn": result = store.attachTurn(op.stepId, op.turnId, at); break;
        case "keepAgentAnswer": result = store.keepAgentAnswer(op.stepId, op.deliveryId, op.output, at); break;
        case "recordUsedSettings": result = store.recordUsedSettings(op.stepId, op.used); break;
        case "addOutput": result = store.addOutput(op.output, at); break;
        case "claimOutput": result = store.claimOutput(op.stepId, at); break;
        case "endOutput": result = store.endOutput(op.stepId, op.status, op.reason, at); break;
        case "addWebhookReceipt": result = store.addWebhookReceipt(op.receipt); break;
        case "hasWebhookReceipt": result = store.hasWebhookReceipt(op.receipt); break;
        case "run": result = store.run(op.runId); break;
        case "steps": result = store.steps(op.runId); break;
        case "step": result = store.step(op.stepId); break;
        case "earlierAttempts": { const s = store.step(op.stepId); result = s ? store.earlierAttempts(s, op.limit) : []; break; }
        case "runningAgentStep": result = store.runningAgentStep(op.deliveryId); break;
        case "openSteps": result = store.openSteps(); break;
        case "latestDone": result = [...store.latestDone(op.workflowId).values()]; break;
        case "latestSettled": result = [...store.latestSettled(op.workflowId).values()]; break;
        case "mediaOutputs": result = store.mediaOutputs(); break;
        case "handoffSource": result = store.handoffSource(op.runId); break;
        case "output": result = store.output(op.stepId); break;
        case "page": result = store.page(op.workflowId, op.before, op.limit, publicStep); break;
        default: throw new Error(`unknown op ${op.op}`);
      }
    } catch (e) {
      result = { error: (e as Error).message };
    }
    if (op.op === "page" && result && !result.error) result = JSON.parse(JSON.stringify(result));
    ops.push(JSON.parse(JSON.stringify(op)));
    results.push(result === undefined ? null : JSON.parse(JSON.stringify(result)));
  }
  cases.push({ name: `scenario ${scenario}`, method: "workflows:runstore.scenario", params: { ops }, outcome: { result: results } });
  db.close();
}
void publicRun;
writeFileSync(join(out, "runstore.json"), `${JSON.stringify(cases)}\n`);
rmSync(root, { recursive: true, force: true });
const errors = cases.flatMap((c) => c.outcome.result).filter((r: Any) => r && typeof r === "object" && !Array.isArray(r) && Object.keys(r).length === 1 && r.error);
console.log(`runstore ${cases.length} scenarios, ${errors.length} op errors`, [...new Set(errors.map((e: Any) => e.error))].slice(0, 8));
