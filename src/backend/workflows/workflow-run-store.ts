import {
  isWorkflowFields,
  isWorkflowGraph,
  isWorkflowStepSource,
  WORKFLOW_BRANCHES,
  WORKFLOW_NODE_KINDS,
  WORKFLOW_RUN_SOURCES,
  WORKFLOW_RUN_STATUSES,
  WORKFLOW_STEP_STATUSES,
  type WorkflowBranch,
  type WorkflowFields,
  type WorkflowGraph,
  type WorkflowNodeKind,
  type WorkflowRun,
  type WorkflowRunPage,
  type WorkflowRunSource,
  type WorkflowRunStatus,
  type WorkflowStep,
  type WorkflowStepSource,
  type WorkflowStepStatus,
} from "@codebot/contracts/ipc";
import { type DynamicRecord, isOneOf } from "@codebot/contracts/runtime-values";
import type { CodeBotDatabase } from "../codebot-database";
import {
  checkedColumn,
  databaseRow,
  databaseRows,
  optionalStringColumn,
  placeholders,
  requiredNumberColumn,
  requiredStringColumn,
} from "../database/database-rows";
import { workflowsGoToRust } from "../database/workflows-route";
import { webhookReceiptCutoff } from "../webhook-route-store";
import type { RustWrite } from "./workflow-github-store";
import { workflowTransaction } from "./workflow-transaction";

type Bound = string | number | null;

export interface StoredWorkflowRun extends WorkflowRun {
  graph: WorkflowGraph;
  fromNodeId: string | null;
  scheduledFor: string | null;
  payload: string | null;
}

export interface StoredWorkflowStep extends WorkflowStep {
  kind: WorkflowNodeKind;
  input: string;
  settings: WorkflowFields | null;
  sources: readonly WorkflowStepSource[] | null;
  deliveryId: string | null;
  turnId: string | null;
  createdAt: string;
  sequence: number;
}

const OPEN_STEP_STATUSES = ["running", "approval"] as const satisfies readonly WorkflowStepStatus[];
export function isOpenStep(step: Pick<WorkflowStep, "status">): boolean {
  return isOneOf(OPEN_STEP_STATUSES, step.status);
}
const OPEN_RUN_STATUSES = ["running", "approval", "stopping"] as const satisfies readonly WorkflowRunStatus[];

export interface WorkflowMediaOutput {
  attachmentId: string;
  workflowId: string;
  endedAt: string | null;
}

export interface WorkflowWebhookReceipt {
  workflowId: string;
  nodeId: string;
  deliveryId: string;
  status: "started" | "ignored";
  reason: "busy" | "refused" | null;
  runId: string | null;
  receivedAt: string;
}

const OUTPUT_STATUSES = ["pending", "sending", "sent", "failed", "uncertain"] as const;
export type WorkflowOutputEnd = Exclude<(typeof OUTPUT_STATUSES)[number], "pending" | "sending">;

export interface WorkflowOutputDelivery {
  stepId: string;
  connectionId: string;
  placeId: string;
  text: string;
  status: (typeof OUTPUT_STATUSES)[number];
  reason: string | null;
}

export interface NewWorkflowRun {
  workflowId: string;
  triggerNodeId: string | null;
  fromNodeId: string | null;
  source: WorkflowRunSource;
  scheduledFor: string | null;
  idempotencyKey: string;
  revision: number;
  graph: WorkflowGraph;
  payload: string | null;
}

export interface NewWorkflowStep {
  workflowId: string;
  runId: string | null;
  nodeId: string;
  kind: WorkflowNodeKind;
  requestId: string;
  agentId: string | null;
  status: WorkflowStepStatus;
  input: string;
  settings?: WorkflowFields | null;
  sources?: readonly WorkflowStepSource[] | null;
  output?: string | null;
  branch?: WorkflowBranch | null;
  error?: string | null;
}

export interface WorkflowStepEnd {
  status: Exclude<WorkflowStepStatus, "running" | "approval">;
  output?: string | null;
  branch?: WorkflowBranch | null;
  error?: string | null;
}

export class WorkflowRunStore {
  readonly #database: CodeBotDatabase;
  readonly #createId: () => string;

  constructor(options: { database: CodeBotDatabase; createId?: () => string }) {
    this.#database = options.database;
    this.#createId = options.createId ?? (() => crypto.randomUUID());
  }

  /**
   * `created` is the TS callback that adds more rows in the same transaction. `follow` is the same writes as Rust
   * calls (built from the new run id): with it, the whole start is ONE Rust transaction; without it, a start that has a
   * `created` callback stays on the TS path.
   */
  startRun(
    input: NewWorkflowRun,
    now = new Date(),
    created?: (run: StoredWorkflowRun) => void,
    follow?: (run: { id: string; startedAt: string }) => readonly RustWrite[],
  ): { run: StoredWorkflowRun; created: boolean } {
    const rust = created === undefined || follow !== undefined ? workflowsGoToRust(this.#database) : null;
    if (rust) {
      // Like TS, take an id only for a new run: a repeat of an idempotency key answers the stored run.
      const known = this.#get(
        "runIdByKey",
        "SELECT run_id FROM workflow_runs WHERE workflow_id = ? AND idempotency_key = ?",
        [input.workflowId, input.idempotencyKey],
      );
      if (known) {
        const run = this.run(requiredStringColumn(known, "run_id"));
        if (run) return { run, created: false };
      }
      const runId = this.#createId();
      const startedAt = now.toISOString();
      const result = rust.call<{ created: boolean; runId: string }>("db:workflows.startRunWith", {
        workflowId: input.workflowId,
        idempotencyKey: input.idempotencyKey,
        runId,
        triggerNodeId: input.triggerNodeId,
        fromNodeId: input.fromNodeId,
        source: input.source,
        scheduledFor: input.scheduledFor,
        revision: input.revision,
        graphJson: JSON.stringify(input.graph),
        payload: input.payload,
        now: startedAt,
        after: follow ? follow({ id: runId, startedAt }) : [],
      });
      const run = this.run(result.runId);
      if (!run) throw new Error("A new workflow run was not stored.");
      return { run, created: result.created };
    }
    return this.#transaction(() => {
      const db = this.#database.connection;
      const existing = databaseRow(
        db
          .prepare("SELECT run_id FROM workflow_runs WHERE workflow_id = ? AND idempotency_key = ?")
          .get(input.workflowId, input.idempotencyKey),
      );
      if (existing) {
        const run = this.run(requiredStringColumn(existing, "run_id"));
        if (run) return { run, created: false };
      }
      const numbered = databaseRow(
        db
          .prepare(
            "UPDATE workflows SET next_run_number = next_run_number + 1 WHERE workflow_id = ? RETURNING next_run_number - 1 AS number",
          )
          .get(input.workflowId),
      );
      if (!numbered) throw new Error("The workflow of a new run does not exist.");
      const runId = this.#createId();
      const at = now.toISOString();
      db.prepare(
        `INSERT INTO workflow_runs (run_id, workflow_id, number, trigger_node_id, from_node_id, source, scheduled_for,
          idempotency_key, graph_revision, graph_json, payload, status, started_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', ?, ?)`,
      ).run(
        runId,
        input.workflowId,
        requiredNumberColumn(numbered, "number"),
        input.triggerNodeId,
        input.fromNodeId,
        input.source,
        input.scheduledFor,
        input.idempotencyKey,
        input.revision,
        JSON.stringify(input.graph),
        input.payload,
        at,
        at,
      );
      const run = this.run(runId);
      if (!run) throw new Error("A new workflow run was not stored.");
      created?.(run);
      return { run, created: true };
    });
  }

  hasWebhookReceipt(receipt: Pick<WorkflowWebhookReceipt, "workflowId" | "nodeId" | "deliveryId" | "receivedAt">) {
    return (
      this.#get(
        "hasReceipt",
        `SELECT 1 AS found FROM workflow_webhook_receipts
         WHERE workflow_id = ? AND node_id = ? AND delivery_id = ? AND received_at >= ?`,
        [receipt.workflowId, receipt.nodeId, receipt.deliveryId, webhookReceiptCutoff(receipt.receivedAt)],
      ) !== null
    );
  }

  /** The Rust call of `addWebhookReceipt` (takes the receipt id now). */
  receiptWrite(receipt: WorkflowWebhookReceipt): RustWrite {
    return {
      op: "addReceipt",
      input: { ...receipt, receiptId: this.#createId(), cutoff: webhookReceiptCutoff(receipt.receivedAt) },
    };
  }

  addWebhookReceipt(receipt: WorkflowWebhookReceipt): void {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      rust.call("db:workflows.addReceipt", this.receiptWrite(receipt).input);
      return;
    }
    this.#transaction(() => {
      const db = this.#database.connection;
      db.prepare("DELETE FROM workflow_webhook_receipts WHERE received_at < ?").run(
        webhookReceiptCutoff(receipt.receivedAt),
      );
      db.prepare(
        `INSERT INTO workflow_webhook_receipts (receipt_id, workflow_id, node_id, delivery_id, status, reason, run_id,
           received_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(workflow_id, node_id, delivery_id) DO UPDATE SET status = excluded.status,
           reason = excluded.reason, run_id = excluded.run_id, received_at = excluded.received_at`,
      ).run(
        this.#createId(),
        receipt.workflowId,
        receipt.nodeId,
        receipt.deliveryId,
        receipt.status,
        receipt.reason,
        receipt.runId,
        receipt.receivedAt,
      );
    });
  }

  run(runId: string): StoredWorkflowRun | null {
    const row = this.#get("run", `${RUN_SELECT} WHERE run_id = ?`, [runId]);
    return row ? strictRun(row) : null;
  }

  handoffSource(runId: string): WorkflowRunSource | null {
    const run = this.#get("handoffRun", "SELECT source FROM workflow_runs WHERE run_id = ?", [runId]);
    if (run) return isOneOf(WORKFLOW_RUN_SOURCES, run.source) ? run.source : null;
    const alone = this.#get(
      "handoffSolo",
      "SELECT 1 AS found FROM workflow_steps WHERE step_id = ? AND run_id IS NULL",
      [runId],
    );
    return alone === null ? null : "manual";
  }

  openRuns(): StoredWorkflowRun[] {
    return this.#all(
      "openRuns",
      `${RUN_SELECT} WHERE status IN (${placeholders(OPEN_RUN_STATUSES)}) ORDER BY started_at, run_id`,
      [...OPEN_RUN_STATUSES],
      [],
    ).flatMap((row) => readableRun(row) ?? []);
  }

  unreadableOpenRunIds(): Set<string> {
    return new Set(
      this.#all(
        "openRunGraphs",
        `SELECT run_id, graph_json FROM workflow_runs WHERE status IN (${placeholders(OPEN_RUN_STATUSES)})`,
        [...OPEN_RUN_STATUSES],
        [],
      ).flatMap((row) => (runGraph(row) ? [] : [requiredStringColumn(row, "run_id")])),
    );
  }

  setRunStatus(runId: string, status: WorkflowRunStatus, error: string | null, now = new Date()): boolean {
    const at = now.toISOString();
    const ended = isOneOf(OPEN_RUN_STATUSES, status) ? null : at;
    return (
      this.#exec(
        "setRunStatus",
        `UPDATE workflow_runs SET status = ?, error = ?, ended_at = ?, updated_at = ?
         WHERE run_id = ? AND status IN (${placeholders(OPEN_RUN_STATUSES)}) AND (status <> ? OR error IS NOT ?)`,
        [status, error, ended, at, runId, ...OPEN_RUN_STATUSES, status, error],
        [status, error, ended, at, runId, status, error],
      ) > 0
    );
  }

  reopenRun(runId: string, now = new Date()): boolean {
    return (
      this.#exec(
        "reopenRun",
        `UPDATE workflow_runs SET status = 'running', error = NULL, ended_at = NULL, updated_at = ?
         WHERE run_id = ? AND status IN ('done', 'failed', 'stopped')`,
        [now.toISOString(), runId],
      ) > 0
    );
  }

  steps(runId: string): StoredWorkflowStep[] {
    return this.#all("steps", `${STEP_SELECT} WHERE run_id = ? ORDER BY created_at, attempt, step_id`, [runId]).map(
      toStep,
    );
  }

  step(stepId: string): StoredWorkflowStep | null {
    const row = this.#get("step", `${STEP_SELECT} WHERE step_id = ?`, [stepId]);
    return row ? toStep(row) : null;
  }

  earlierAttempts(step: StoredWorkflowStep, limit: number): StoredWorkflowStep[] {
    const rows =
      step.runId === null
        ? this.#all(
            "earlierSolo",
            `${STEP_SELECT} WHERE run_id IS NULL AND workflow_id = ? AND node_id = ? AND rowid < ? ORDER BY rowid DESC LIMIT ?`,
            [step.workflowId, step.nodeId, step.sequence, limit],
          )
        : this.#all(
            "earlierRun",
            `${STEP_SELECT} WHERE run_id = ? AND node_id = ? AND attempt < ? ORDER BY attempt DESC LIMIT ?`,
            [step.runId, step.nodeId, step.attempt, limit],
          );
    return rows.map(toStep);
  }

  runningAgentStep(deliveryId: string): StoredWorkflowStep | null {
    const row = this.#get(
      "runningAgentStep",
      `${STEP_SELECT} WHERE delivery_id = ? AND status = 'running' AND kind = 'agent'`,
      [deliveryId],
    );
    return row ? toStep(row) : null;
  }

  keepAgentAnswer(stepId: string, deliveryId: string, output: string, now = new Date()): boolean {
    return (
      this.#exec(
        "keepAgentAnswer",
        "UPDATE workflow_steps SET output = ?, updated_at = ? WHERE step_id = ? AND delivery_id = ? AND status = 'running'",
        [output, now.toISOString(), stepId, deliveryId],
      ) > 0
    );
  }

  openSteps(): StoredWorkflowStep[] {
    return this.#all(
      "openSteps",
      `${STEP_SELECT} WHERE status IN (${placeholders(OPEN_STEP_STATUSES)}) ORDER BY created_at, step_id`,
      [...OPEN_STEP_STATUSES],
      [],
    ).map(toStep);
  }

  latestDone(workflowId: string): Map<string, StoredWorkflowStep> {
    const rows = this.#all(
      "latestDone",
      `${STEP_SELECT} WHERE workflow_id = ? AND status = 'done'
         AND (run_id IS NULL OR request_id <> run_id || ':' || node_id || ':reused')
       ORDER BY created_at, attempt, step_id`,
      [workflowId],
    ).map(toStep);
    return new Map(rows.map((step) => [step.nodeId, step]));
  }

  latestSettled(workflowId: string): Map<string, StoredWorkflowStep> {
    const rows = this.#all(
      "latestSettled",
      `${STEP_SELECT} WHERE workflow_id = ? AND status IN ('done', 'failed', 'stopped')
         AND (run_id IS NULL OR request_id <> run_id || ':' || node_id || ':reused')
       ORDER BY created_at, attempt, step_id`,
      [workflowId],
    ).map(toStep);
    return new Map(rows.map((step) => [step.nodeId, step]));
  }

  mediaOutputs(): WorkflowMediaOutput[] {
    return this.#all(
      "mediaOutputs",
      `SELECT output, workflow_id, ended_at FROM workflow_steps
       WHERE kind = 'image' AND status = 'done' AND output IS NOT NULL
       ORDER BY created_at, step_id`,
      [],
    ).map((row) => ({
      attachmentId: requiredStringColumn(row, "output"),
      workflowId: requiredStringColumn(row, "workflow_id"),
      endedAt: optionalStringColumn(row, "ended_at"),
    }));
  }

  addStep(input: NewWorkflowStep, now = new Date()): StoredWorkflowStep {
    const rust = workflowsGoToRust(this.#database);
    if (rust) {
      const row = rust.call<unknown>("db:workflows.addStep", this.stepWrite(input, now).input);
      const stored = databaseRow(row);
      if (!stored) throw new Error("A new workflow step was not stored.");
      return toStep(stored);
    }
    return this.#addStepTs(input, now);
  }

  /** The Rust call of `addStep` (takes the step id now). */
  stepWrite(input: NewWorkflowStep, now: Date): RustWrite {
    return {
      op: "addStep",
      input: {
        stepId: this.#createId(),
        workflowId: input.workflowId,
        runId: input.runId,
        nodeId: input.nodeId,
        requestId: input.requestId,
        kind: input.kind,
        agentId: input.agentId,
        status: input.status,
        input: input.input,
        settingsJson: input.settings ? JSON.stringify(input.settings) : null,
        sourcesJson: input.sources ? JSON.stringify(input.sources) : null,
        output: input.output ?? null,
        branch: input.branch ?? null,
        error: input.error ?? null,
        now: now.toISOString(),
      },
    };
  }

  #addStepTs(input: NewWorkflowStep, now: Date): StoredWorkflowStep {
    return this.#transaction(() => {
      const db = this.#database.connection;
      const existing = databaseRow(
        db
          .prepare("SELECT step_id FROM workflow_steps WHERE workflow_id = ? AND request_id = ?")
          .get(input.workflowId, input.requestId),
      );
      if (existing) {
        const step = this.step(requiredStringColumn(existing, "step_id"));
        if (step) return step;
      }
      const attempt =
        input.runId === null
          ? 1
          : requiredNumberColumn(
              databaseRow(
                db
                  .prepare(
                    "SELECT COALESCE(MAX(attempt), 0) + 1 AS attempt FROM workflow_steps WHERE run_id = ? AND node_id = ?",
                  )
                  .get(input.runId, input.nodeId),
              ) ?? {},
              "attempt",
            );
      const stepId = this.#createId();
      const at = now.toISOString();
      const ended = isOneOf(OPEN_STEP_STATUSES, input.status) ? null : at;
      db.prepare(
        `INSERT INTO workflow_steps (step_id, workflow_id, run_id, node_id, attempt, request_id, kind, agent_id, status,
          input, settings_json, sources_json, output, branch, error, started_at, ended_at, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      ).run(
        stepId,
        input.workflowId,
        input.runId,
        input.nodeId,
        attempt,
        input.requestId,
        input.kind,
        input.agentId,
        input.status,
        input.input,
        input.settings ? JSON.stringify(input.settings) : null,
        input.sources ? JSON.stringify(input.sources) : null,
        input.output ?? null,
        input.branch ?? null,
        input.error ?? null,
        at,
        ended,
        at,
        at,
      );
      const step = this.step(stepId);
      if (!step) throw new Error("A new workflow step was not stored.");
      return step;
    });
  }

  recordUsedSettings(stepId: string, used: WorkflowFields): void {
    const settings = this.step(stepId)?.settings;
    if (!settings) return;
    this.#exec("recordUsedSettings", "UPDATE workflow_steps SET settings_json = ? WHERE step_id = ?", [
      JSON.stringify({ ...settings, ...used }),
      stepId,
    ]);
  }

  attachDelivery(stepId: string, deliveryId: string, now = new Date()): void {
    this.#exec(
      "attachDelivery",
      "UPDATE workflow_steps SET delivery_id = ?, updated_at = ? WHERE step_id = ? AND delivery_id IS NULL",
      [deliveryId, now.toISOString(), stepId],
    );
  }

  replaceDelivery(stepId: string, deliveryId: string, nextDeliveryId: string, now = new Date()): boolean {
    return (
      this.#exec(
        "replaceDelivery",
        "UPDATE workflow_steps SET delivery_id = ?, turn_id = NULL, updated_at = ? WHERE step_id = ? AND delivery_id = ? AND status = 'running'",
        [nextDeliveryId, now.toISOString(), stepId, deliveryId],
      ) > 0
    );
  }

  attachTurn(stepId: string, turnId: string, now = new Date()): void {
    this.#exec(
      "attachTurn",
      "UPDATE workflow_steps SET turn_id = ?, updated_at = ? WHERE step_id = ? AND turn_id IS NOT ?",
      [turnId, now.toISOString(), stepId, turnId],
    );
  }

  awaitApproval(stepId: string, now = new Date()): boolean {
    return (
      this.#exec(
        "awaitApproval",
        "UPDATE workflow_steps SET status = 'approval', updated_at = ? WHERE step_id = ? AND status = 'running'",
        [now.toISOString(), stepId],
      ) > 0
    );
  }

  settleStep(stepId: string, end: WorkflowStepEnd, now = new Date()): boolean {
    const at = now.toISOString();
    const bound = [end.status, end.output ?? null, end.branch ?? null, end.error ?? null, at, at, at, stepId];
    return (
      this.#exec(
        "settleStep",
        `UPDATE workflow_steps SET status = ?, output = ?, branch = ?, error = ?, ended_at = ?, updated_at = ?,
          started_at = COALESCE(started_at, ?)
         WHERE step_id = ? AND status IN (${placeholders(OPEN_STEP_STATUSES)})`,
        [...bound, ...OPEN_STEP_STATUSES],
        bound,
      ) > 0
    );
  }

  addOutput(output: Pick<WorkflowOutputDelivery, "stepId" | "connectionId" | "placeId" | "text">, now = new Date()) {
    const at = now.toISOString();
    this.#exec(
      "addOutput",
      `INSERT OR IGNORE INTO workflow_output_deliveries
         (step_id, connection_id, place_id, text, status, created_at, updated_at)
       VALUES (?, ?, ?, ?, 'pending', ?, ?)`,
      [output.stepId, output.connectionId, output.placeId, output.text, at, at],
    );
  }

  output(stepId: string): WorkflowOutputDelivery | null {
    const row = this.#get("output", "SELECT * FROM workflow_output_deliveries WHERE step_id = ?", [stepId]);
    return row ? toOutput(row) : null;
  }

  claimOutput(stepId: string, now = new Date()): boolean {
    return (
      this.#exec(
        "claimOutput",
        `UPDATE workflow_output_deliveries SET status = 'sending', attempts = attempts + 1, updated_at = ?
         WHERE step_id = ? AND status = 'pending'`,
        [now.toISOString(), stepId],
      ) > 0
    );
  }

  endOutput(stepId: string, status: WorkflowOutputEnd, reason: string | null, now = new Date()): void {
    const at = now.toISOString();
    this.#exec(
      "endOutput",
      `UPDATE workflow_output_deliveries SET status = ?, reason = ?, sent_at = ?, updated_at = ?
       WHERE step_id = ? AND status IN ('pending', 'sending')`,
      [status, reason, status === "sent" ? at : null, at, stepId],
    );
  }

  page(
    workflowId: string,
    before: string | undefined,
    limit: number,
    shown: (step: StoredWorkflowStep) => WorkflowStep,
  ): WorkflowRunPage {
    const cursor = before === undefined ? null : runCursor(before);
    const rows = (
      cursor === null
        ? this.#all("pageFirst", `${RUN_SELECT} WHERE workflow_id = ? ORDER BY started_at DESC, run_id DESC LIMIT ?`, [
            workflowId,
            limit + 1,
          ])
        : this.#all(
            "pageBefore",
            `${RUN_SELECT} WHERE workflow_id = ? AND (started_at < ? OR (started_at = ? AND run_id < ?))
             ORDER BY started_at DESC, run_id DESC LIMIT ?`,
            [workflowId, cursor.startedAt, cursor.startedAt, cursor.runId, limit + 1],
          )
    ).map((row) => toRun(row, runGraph(row) ?? { nodes: [], edges: [], strokes: [] }));
    const runs = rows.slice(0, limit);
    const last = runs.at(-1);
    const soloSteps =
      before === undefined
        ? this.#all(
            "pageSolo",
            `${STEP_SELECT} WHERE workflow_id = ? AND run_id IS NULL ORDER BY created_at DESC, step_id DESC LIMIT ?`,
            [workflowId, limit],
          ).map(toStep)
        : [];
    return {
      runs: runs.map((run) => ({ run: publicRun(run), steps: this.steps(run.id).map(shown) })),
      soloSteps: soloSteps.map(shown),
      nextBefore: rows.length > limit && last ? `${last.startedAt}|${last.id}` : null,
    };
  }

  /** One catalogue statement on Rust (`db:workflows.q`) or the same SQL on the TS connection. */
  #all(op: string, sql: string, args: readonly Bound[], rustArgs: readonly Bound[] = args): DynamicRecord[] {
    const rust = workflowsGoToRust(this.#database);
    return databaseRows(
      rust ? rust.call("db:workflows.q", { op, args: rustArgs }) : this.#database.connection.prepare(sql).all(...args),
    );
  }

  #get(op: string, sql: string, args: readonly Bound[]): DynamicRecord | null {
    const rust = workflowsGoToRust(this.#database);
    return databaseRow(
      rust ? rust.call("db:workflows.q", { op, args }) : this.#database.connection.prepare(sql).get(...args),
    );
  }

  #exec(op: string, sql: string, args: readonly Bound[], rustArgs: readonly Bound[] = args): number {
    const rust = workflowsGoToRust(this.#database);
    return rust
      ? rust.call<number>("db:workflows.q", { op, args: rustArgs })
      : Number(this.#database.connection.prepare(sql).run(...args).changes);
  }

  #transaction<T>(work: () => T): T {
    return workflowTransaction(this.#database, work);
  }
}

function runCursor(before: string): { startedAt: string; runId: string } {
  const bar = before.lastIndexOf("|");
  return bar < 0 ? { startedAt: before, runId: "" } : { startedAt: before.slice(0, bar), runId: before.slice(bar + 1) };
}

export function publicRun(run: StoredWorkflowRun): WorkflowRun {
  return {
    id: run.id,
    workflowId: run.workflowId,
    number: run.number,
    triggerNodeId: run.triggerNodeId,
    source: run.source,
    status: run.status,
    error: run.error,
    startedAt: run.startedAt,
    endedAt: run.endedAt,
  };
}

export function publicStep(step: StoredWorkflowStep): WorkflowStep {
  return {
    id: step.id,
    workflowId: step.workflowId,
    runId: step.runId,
    nodeId: step.nodeId,
    attempt: step.attempt,
    agentId: step.agentId,
    status: step.status,
    output: step.output,
    branch: step.branch,
    error: step.error,
    startedAt: step.startedAt,
    endedAt: step.endedAt,
  };
}

const RUN_SELECT = `
  SELECT run_id, workflow_id, number, trigger_node_id, from_node_id, source, scheduled_for, graph_json, payload,
    status, error, started_at, ended_at
  FROM workflow_runs`;

const STEP_SELECT = `
  SELECT step_id, workflow_id, run_id, node_id, attempt, kind, agent_id, status, delivery_id, turn_id, input,
    settings_json, sources_json, output, branch, error, started_at, ended_at, created_at, rowid AS sequence
  FROM workflow_steps`;

function runGraph(row: DynamicRecord): WorkflowGraph | null {
  const text = row.graph_json;
  if (typeof text !== "string") return null;
  try {
    const graph = JSON.parse(text);
    return isWorkflowGraph(graph) ? graph : null;
  } catch {
    return null;
  }
}

function readableRun(row: DynamicRecord): StoredWorkflowRun | null {
  const graph = runGraph(row);
  return graph ? toRun(row, graph) : null;
}

function strictRun(row: DynamicRecord): StoredWorkflowRun {
  const run = readableRun(row);
  if (!run) throw new Error("Invalid SQLite column: workflow_runs.graph_json");
  return run;
}

function toRun(row: DynamicRecord, graph: WorkflowGraph): StoredWorkflowRun {
  return {
    id: requiredStringColumn(row, "run_id"),
    workflowId: requiredStringColumn(row, "workflow_id"),
    number: requiredNumberColumn(row, "number"),
    triggerNodeId: optionalStringColumn(row, "trigger_node_id"),
    fromNodeId: optionalStringColumn(row, "from_node_id"),
    source: checkedColumn(row, "source", WORKFLOW_RUN_SOURCES),
    status: checkedColumn(row, "status", WORKFLOW_RUN_STATUSES),
    error: optionalStringColumn(row, "error"),
    startedAt: requiredStringColumn(row, "started_at"),
    endedAt: optionalStringColumn(row, "ended_at"),
    scheduledFor: optionalStringColumn(row, "scheduled_for"),
    payload: optionalStringColumn(row, "payload"),
    graph,
  };
}

function isWorkflowStepSources(value: unknown): value is WorkflowStepSource[] {
  return Array.isArray(value) && value.every(isWorkflowStepSource);
}

function jsonColumn<T>(row: DynamicRecord, column: string, valid: (value: unknown) => value is T): T | null {
  const text = optionalStringColumn(row, column);
  if (text === null) return null;
  const value = JSON.parse(text);
  if (!valid(value)) throw new Error(`Invalid SQLite column: workflow_steps.${column}`);
  return value;
}

function toStep(row: DynamicRecord): StoredWorkflowStep {
  const branch = row.branch;
  return {
    id: requiredStringColumn(row, "step_id"),
    workflowId: requiredStringColumn(row, "workflow_id"),
    runId: optionalStringColumn(row, "run_id"),
    nodeId: requiredStringColumn(row, "node_id"),
    attempt: requiredNumberColumn(row, "attempt"),
    kind: checkedColumn(row, "kind", WORKFLOW_NODE_KINDS),
    agentId: optionalStringColumn(row, "agent_id"),
    status: checkedColumn(row, "status", WORKFLOW_STEP_STATUSES),
    deliveryId: optionalStringColumn(row, "delivery_id"),
    turnId: optionalStringColumn(row, "turn_id"),
    input: requiredStringColumn(row, "input"),
    settings: jsonColumn(row, "settings_json", isWorkflowFields),
    sources: jsonColumn(row, "sources_json", isWorkflowStepSources),
    output: optionalStringColumn(row, "output"),
    branch: isOneOf(WORKFLOW_BRANCHES, branch) ? branch : null,
    error: optionalStringColumn(row, "error"),
    startedAt: optionalStringColumn(row, "started_at"),
    endedAt: optionalStringColumn(row, "ended_at"),
    createdAt: requiredStringColumn(row, "created_at"),
    sequence: requiredNumberColumn(row, "sequence"),
  };
}

function toOutput(row: DynamicRecord): WorkflowOutputDelivery {
  return {
    stepId: requiredStringColumn(row, "step_id"),
    connectionId: requiredStringColumn(row, "connection_id"),
    placeId: requiredStringColumn(row, "place_id"),
    text: requiredStringColumn(row, "text"),
    status: checkedColumn(row, "status", OUTPUT_STATUSES),
    reason: optionalStringColumn(row, "reason"),
  };
}
